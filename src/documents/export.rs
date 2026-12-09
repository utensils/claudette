//! Export and "open in browser" (D10): the stored HTML with a
//! `<meta http-equiv="Content-Security-Policy">` carrying the D5 policy
//! minus the header-only directives, so a copy opened outside the app still
//! only reaches the allowlist. The stored version is never changed.

use std::io::Write;
use std::path::{Path, PathBuf};

use super::csp;
use super::error::DocumentError;
use super::html::head_insert_offset;
use super::settings;
use super::store::DocumentStore;

/// A document ready to be written to disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportedDocument {
    /// A safe default file name, e.g. `weekly-report-v3.html`.
    pub file_name: String,
    /// The stored HTML with the meta policy inserted.
    pub html: String,
}

/// `html` with the meta policy for `cdn_hosts` inserted at the start of its
/// head.
pub fn with_meta_csp<S: AsRef<str>>(html: &str, cdn_hosts: &[S]) -> String {
    let tag = format!(
        "<meta http-equiv=\"Content-Security-Policy\" content=\"{}\">",
        csp::meta_policy(cdn_hosts)
    );
    let at = head_insert_offset(html);
    let mut out = String::with_capacity(html.len() + tag.len());
    out.push_str(&html[..at]);
    out.push_str(&tag);
    out.push_str(&html[at..]);
    out
}

/// `title` as a file-name stem: lowercase ASCII letters and digits joined by
/// single hyphens, at most 60 characters, `document` when nothing is left.
fn file_stem(title: &str) -> String {
    let mut stem = String::new();
    for c in title.chars() {
        if c.is_ascii_alphanumeric() {
            stem.push(c.to_ascii_lowercase());
        } else if !stem.is_empty() && !stem.ends_with('-') {
            stem.push('-');
        }
    }
    let stem: String = stem.chars().take(60).collect();
    let stem = stem.trim_end_matches('-');
    if stem.is_empty() {
        "document".to_string()
    } else {
        stem.to_string()
    }
}

impl DocumentStore<'_> {
    /// Version `number` (default: current) as a standalone file. Uses the
    /// CDN allowlist in Settings.
    pub fn export_html(
        &self,
        id: &str,
        number: Option<u32>,
    ) -> Result<ExportedDocument, DocumentError> {
        let doc = self.get(id)?;
        let number = number.unwrap_or(doc.current_version);
        let html = self.version_html(id, number)?;
        let hosts = settings::cdn_allowlist(self.db);
        Ok(ExportedDocument {
            file_name: format!("{}-v{number}.html", file_stem(&doc.title)),
            html: with_meta_csp(&html, &hosts),
        })
    }

    /// Write [`Self::export_html`] to a new private file under `dir` (made if
    /// missing, owner-only on Unix) and return its path. The name is random
    /// and the file is created exclusively, so another user cannot pre-place
    /// a link at it. Callers clear `dir` with [`clear_temp_dir`] at startup.
    pub fn write_temp_export(
        &self,
        id: &str,
        number: Option<u32>,
        dir: &Path,
    ) -> Result<PathBuf, DocumentError> {
        let exported = self.export_html(id, number)?;
        create_private_dir(dir)?;
        let mut file = tempfile::Builder::new()
            .prefix("document-")
            .suffix(".html")
            .tempfile_in(dir)?;
        file.write_all(exported.html.as_bytes())?;
        let (_, path) = file.keep().map_err(|e| e.error)?;
        Ok(path)
    }
}

/// Remove the files [`DocumentStore::write_temp_export`] left in `dir`.
/// Returns how many it removed; a missing `dir` is zero.
pub fn clear_temp_dir(dir: &Path) -> std::io::Result<usize> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Ok(0);
    };
    let mut removed = 0;
    for entry in entries {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            std::fs::remove_file(entry.path())?;
            removed += 1;
        }
    }
    Ok(removed)
}

fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(dir)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;
    use crate::documents::settings::DEFAULT_CDN_ALLOWLIST;
    use crate::model::{DocumentAuthor, NewDocument, WriteOrigin, WriteSource};

    fn meta() -> String {
        format!(
            "<meta http-equiv=\"Content-Security-Policy\" content=\"{}\">",
            csp::meta_policy(DEFAULT_CDN_ALLOWLIST)
        )
    }

    #[test]
    fn meta_policy_has_no_header_only_directives() {
        let m = meta();
        assert!(m.contains("default-src 'none'"));
        assert!(m.contains("connect-src 'none'"));
        assert!(m.contains("https://cdn.jsdelivr.net"));
        assert!(!m.contains("frame-ancestors"));
        assert!(!m.contains("sandbox"));
        // The attribute is double-quoted, so the policy must not carry one.
        assert!(!csp::meta_policy(DEFAULT_CDN_ALLOWLIST).contains('"'));
    }

    #[test]
    fn inserts_into_head_after_doctype() {
        let out = with_meta_csp(
            "<!DOCTYPE html><html lang=en><head><title>x</title></head><body></body></html>",
            DEFAULT_CDN_ALLOWLIST,
        );
        assert_eq!(
            out,
            format!(
                "<!DOCTYPE html><html lang=en><head>{}<title>x</title></head><body></body></html>",
                meta()
            )
        );
    }

    #[test]
    fn inserts_without_head_or_html() {
        let out = with_meta_csp(
            "<!doctype html><html><body>hi</body></html>",
            &["unpkg.com"],
        );
        assert!(out.starts_with("<!doctype html><html><meta http-equiv="));
        let out = with_meta_csp("<p>hi</p>", &["unpkg.com"]);
        assert!(out.starts_with("<meta http-equiv="));
        assert!(out.ends_with("<p>hi</p>"));
        let out = with_meta_csp("", &["unpkg.com"]);
        assert!(out.starts_with("<meta http-equiv="));
    }

    #[test]
    fn markup_in_comments_and_attributes_cannot_capture_the_insert() {
        // Comments are never skipped, so no comment form can swallow the meta:
        // `<!-->` ends a comment at once, and the script after it must come
        // after the policy.
        for html in [
            "<!--><script src=\"https://evil.example/x.js\"></script><!-- -->",
            "<!---><script>x()</script>",
            "<!-- a --!><script>x()</script>",
            "<!-- <head> --><head></head>",
            "<!-- unterminated <head>",
        ] {
            let out = with_meta_csp(html, DEFAULT_CDN_ALLOWLIST);
            let at = out.find("<meta http-equiv").unwrap();
            let script = out.find("<script").unwrap_or(usize::MAX);
            assert!(at <= script, "meta after script in {out}");
            assert!(out.starts_with("<meta http-equiv="), "{out}");
        }
        // A `>` inside a quoted attribute does not end the tag early.
        let out = with_meta_csp(
            r#"<html data-x="a>b"><head data-y=">"><title>t</title>"#,
            DEFAULT_CDN_ALLOWLIST,
        );
        assert!(out.starts_with(r#"<html data-x="a>b"><head data-y=">"><meta http-equiv="#));
        // A comment after `<html>` stops the walk there; the meta still
        // precedes everything the parser would treat as content.
        let out = with_meta_csp(
            "<!doctype html><html><!-- <head> --><head></head>",
            DEFAULT_CDN_ALLOWLIST,
        );
        assert!(out.starts_with("<!doctype html><html><meta http-equiv="));
        // Uppercase tags and a byte order mark.
        let out = with_meta_csp("\u{feff}<HTML><HEAD></HEAD>", DEFAULT_CDN_ALLOWLIST);
        assert!(out.starts_with("\u{feff}<HTML><HEAD><meta http-equiv="));
    }

    fn store_with_doc(dir: &tempfile::TempDir) -> (Database, String) {
        let db = crate::db::test_support::setup_db_with_workspace();
        let store = DocumentStore::new(&db, dir.path().join("docs"));
        let r = store
            .create(
                &NewDocument {
                    title: Some("Weekly Report".into()),
                    html: "<!doctype html><html><head></head><body>v1</body></html>".into(),
                    ..Default::default()
                },
                &WriteOrigin {
                    source: WriteSource::Mcp,
                    author: DocumentAuthor::default(),
                },
            )
            .unwrap();
        (db, r.document.id)
    }

    #[test]
    fn export_carries_the_meta_csp_and_leaves_the_stored_html_alone() {
        let dir = tempfile::tempdir().unwrap();
        let (db, id) = store_with_doc(&dir);
        let store = DocumentStore::new(&db, dir.path().join("docs"));
        let out = store.export_html(&id, None).unwrap();
        assert_eq!(out.file_name, "weekly-report-v1.html");
        assert!(out.html.contains(&meta()));
        assert!(out.html.contains("<body>v1</body>"));
        assert!(
            !store
                .get_version(&id, None)
                .unwrap()
                .html
                .contains("Content-Security-Policy")
        );
    }

    #[test]
    fn export_follows_the_allowlist_in_settings() {
        let dir = tempfile::tempdir().unwrap();
        let (db, id) = store_with_doc(&dir);
        settings::set_cdn_allowlist(&db, &["example.com".to_string()]).unwrap();
        let store = DocumentStore::new(&db, dir.path().join("docs"));
        let out = store.export_html(&id, Some(1)).unwrap().html;
        assert!(out.contains("https://example.com"));
        assert!(!out.contains("cdn.jsdelivr.net"));
    }

    #[test]
    fn open_in_browser_file_carries_the_meta_csp() {
        let dir = tempfile::tempdir().unwrap();
        let (db, id) = store_with_doc(&dir);
        let store = DocumentStore::new(&db, dir.path().join("docs"));
        let tmp = dir.path().join("open");
        let path = store.write_temp_export(&id, None, &tmp).unwrap();
        assert!(path.starts_with(&tmp));
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(written.contains(&meta()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&tmp), 0o700);
            assert_eq!(mode(&path), 0o600);
        }
        assert_eq!(clear_temp_dir(&tmp).unwrap(), 1);
        assert!(!path.exists());
        assert_eq!(clear_temp_dir(&dir.path().join("missing")).unwrap(), 0);
    }

    #[test]
    fn export_of_a_missing_version_fails() {
        let dir = tempfile::tempdir().unwrap();
        let (db, id) = store_with_doc(&dir);
        let store = DocumentStore::new(&db, dir.path().join("docs"));
        assert!(store.export_html(&id, Some(9)).is_err());
        assert!(store.export_html("nope", None).is_err());
    }

    #[test]
    fn file_stem_is_safe() {
        assert_eq!(
            file_stem("Weekly Report: Q4 / 2026!"),
            "weekly-report-q4-2026"
        );
        assert_eq!(file_stem("../../etc/passwd"), "etc-passwd");
        assert_eq!(file_stem("日本語"), "document");
        assert_eq!(file_stem(&"a".repeat(100)).len(), 60);
    }
}
