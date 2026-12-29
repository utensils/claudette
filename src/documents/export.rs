//! Export and "open in browser" (D10): the stored HTML with a
//! `<meta http-equiv="Content-Security-Policy">` carrying the D5 policy
//! minus the header-only directives, so a copy opened outside the app still
//! only reaches the allowlist. The stored version is never changed.
//!
//! Outside the app `claudette-doc://` does not resolve, so the block kit's
//! `<script src>` is replaced by the kit itself ([`inline_kit`]); inline
//! scripts are already allowed, so the meta policy needs no kit source.
//! The version's block resources sidecar (#1220), if any, is inlined as the
//! same JSON element the doc scheme injects, except in
//! [`DocumentStore::export_html_without_resources`], the form that pages
//! publish (D96).

use std::io::Write;
use std::path::{Path, PathBuf};

use super::csp;
use super::error::DocumentError;
use super::html::{Tag, Token, head_insert_offset, tokenize_at};
use super::scan::{KIT_BLOCKS_URL, KIT_BLOCKS_URL_WINDOWS};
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

const BOM: char = '\u{feff}';

/// `html` with the meta policy for `cdn_hosts` inserted at the start of its
/// head, behind exactly one UTF-8 byte order mark. The mark makes the
/// browser read the file as UTF-8 whatever the document declares, so the
/// policy is always parsed as written.
pub fn with_meta_csp<S: AsRef<str>>(html: &str, cdn_hosts: &[S]) -> String {
    let html = html.strip_prefix(BOM).unwrap_or(html);
    let tag = format!(
        "<meta http-equiv=\"Content-Security-Policy\" content=\"{}\">",
        csp::meta_policy(cdn_hosts)
    );
    let at = head_insert_offset(html);
    let mut out = String::with_capacity(html.len() + tag.len() + 3);
    out.push(BOM);
    out.push_str(&html[..at]);
    out.push_str(&tag);
    out.push_str(&html[at..]);
    out
}

/// Whether a `<script>` start tag loads the block kit the way the app does:
/// a classic script (no `type="module"`) whose `src` is exactly one of the
/// two kit URLs. Exact, like the app's CSP source and `is_kit_url`, so a
/// tag that does not load in the app is not quietly fixed on export either
/// (the save-time scan warns about the module form).
fn is_kit_script(tag: &Tag) -> bool {
    let module = tag
        .attr("type")
        .is_some_and(|t| t.trim().eq_ignore_ascii_case("module"));
    let src = tag
        .attr("src")
        .map(|s| s.trim_matches(|c: char| c.is_ascii_whitespace()));
    !module && matches!(src, Some(s) if s == KIT_BLOCKS_URL || s == KIT_BLOCKS_URL_WINDOWS)
}

/// `kit` made safe inside a `<script>` element: a `</script` would end it
/// early and a `<!--` can change how the rest is tokenized. In JavaScript,
/// `<\/` and `<\!` read the same as `</` and `<!` in strings and regular
/// expressions, the only places either can appear. The kit build refuses
/// both anyway (`scripts/check-kit.mjs`).
fn script_safe(kit: &str) -> String {
    let mut out = String::with_capacity(kit.len());
    let lower = kit.to_ascii_lowercase();
    let mut last = 0;
    for (i, _) in lower.match_indices('<') {
        let rest = &lower[i..];
        if rest.starts_with("</script") || rest.starts_with("<!--") {
            out.push_str(&kit[last..=i]);
            out.push('\\');
            last = i + 1;
        }
    }
    out.push_str(&kit[last..]);
    out
}

/// `html` with every `<script src>` element that loads the block kit
/// replaced: the first by `<script data-claudette-kit>` holding `kit`, the
/// rest removed (the kit defines its elements once). Unchanged when the
/// document does not load the kit.
pub fn inline_kit(html: &str, kit: &str) -> String {
    // (start of the start tag, end of the end tag) of each kit script.
    let mut spans: Vec<(usize, usize)> = Vec::new();
    let mut open: Option<usize> = None;
    tokenize_at(html, |token, at| match token {
        Token::Start(tag) if tag.name == "script" => {
            open = is_kit_script(&tag).then_some(at);
        }
        Token::End(name) if name == "script" => {
            if let Some(start) = open.take() {
                let end = html[at..].find('>').map_or(html.len(), |p| at + p + 1);
                spans.push((start, end));
            }
        }
        _ => {}
    });
    if spans.is_empty() {
        return html.to_string();
    }
    let mut out = String::with_capacity(html.len() + kit.len());
    let mut last = 0;
    for (i, (start, end)) in spans.iter().enumerate() {
        out.push_str(&html[last..*start]);
        if i == 0 {
            out.push_str("<script data-claudette-kit>");
            out.push_str(&script_safe(kit));
            out.push_str("</script>");
        }
        last = *end;
    }
    out.push_str(&html[last..]);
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
    /// CDN allowlist in Settings. The block kit is not inlined; see
    /// [`Self::export_html_with_kit`].
    pub fn export_html(
        &self,
        id: &str,
        number: Option<u32>,
    ) -> Result<ExportedDocument, DocumentError> {
        self.export_html_with_kit(id, number, None)
    }

    /// [`Self::export_html`], with the block kit inlined ([`inline_kit`])
    /// when `kit` is given, so blocks draw without the app.
    pub fn export_html_with_kit(
        &self,
        id: &str,
        number: Option<u32>,
        kit: Option<&str>,
    ) -> Result<ExportedDocument, DocumentError> {
        self.export(id, number, kit, true)
    }

    /// [`Self::export_html`] without the version's block resources (#1220):
    /// the stored HTML behind the meta policy and nothing read from the
    /// workspace. This is what leaves the machine as a public page or a
    /// private link (D96); the sidecar is not read at all.
    pub fn export_html_without_resources(
        &self,
        id: &str,
        number: Option<u32>,
    ) -> Result<ExportedDocument, DocumentError> {
        self.export(id, number, None, false)
    }

    fn export(
        &self,
        id: &str,
        number: Option<u32>,
        kit: Option<&str>,
        resources: bool,
    ) -> Result<ExportedDocument, DocumentError> {
        let doc = self.get(id)?;
        let number = number.unwrap_or(doc.current_version);
        let mut html = self.version_html(id, number)?;
        if let Some(kit) = kit {
            html = inline_kit(&html, kit);
        }
        if resources {
            html = self.with_resources(id, number, html);
        }
        let hosts = settings::cdn_allowlist(self.db);
        Ok(ExportedDocument {
            file_name: format!("{}-v{number}.html", file_stem(&doc.title)),
            html: with_meta_csp(&html, &hosts),
        })
    }

    /// `html` with the version's block resources (#1220) inlined as the app
    /// serves them, so file-backed blocks draw offline too. A sidecar that
    /// cannot be read degrades as serving does: the export goes out without
    /// it and those blocks show "not available in this document".
    fn with_resources(&self, id: &str, number: u32, html: String) -> String {
        let sidecar = self.blobs.read_resources(id, number).unwrap_or_else(|e| {
            tracing::warn!(
                target: "claudette::documents",
                document_id = id,
                version = number,
                error = %e,
                "exporting without the version's block resources, which could not be read"
            );
            None
        });
        match sidecar
            .as_deref()
            .and_then(super::resources::resources_element)
        {
            Some(element) => super::protocol::insert_before_body_close(&html, &element),
            None => html,
        }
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
        self.write_temp_export_with_kit(id, number, dir, None)
    }

    /// [`Self::write_temp_export`] of [`Self::export_html_with_kit`].
    pub fn write_temp_export_with_kit(
        &self,
        id: &str,
        number: Option<u32>,
        dir: &Path,
        kit: Option<&str>,
    ) -> Result<PathBuf, DocumentError> {
        let exported = self.export_html_with_kit(id, number, kit)?;
        prepare_dir(dir)?;
        let mut file = tempfile::Builder::new()
            .prefix("document-")
            .suffix(".html")
            .tempfile_in(dir)?;
        file.write_all(exported.html.as_bytes())?;
        let (_, path) = file.keep().map_err(|e| e.error)?;
        Ok(path)
    }
}

/// The export folder: `<data_dir>/documents-export-tmp`, beside (not inside)
/// the documents folder, so it is per user and per data dir and the orphan
/// sweep never looks at it.
pub fn export_dir() -> PathBuf {
    crate::path::data_dir().join("documents-export-tmp")
}

/// Check `dir` is a real directory we own and make it private. Returns
/// `Ok(false)` when it does not exist. A symlink, a non-directory or a
/// folder owned by someone else is refused.
fn verify_dir(dir: &Path) -> std::io::Result<bool> {
    let meta = match std::fs::symlink_metadata(dir) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    let refuse = |why: &str| {
        Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!("{}: {why}", dir.display()),
        ))
    };
    if !meta.file_type().is_dir() {
        return refuse("not a plain folder");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        // SAFETY: geteuid has no preconditions and cannot fail.
        if meta.uid() != unsafe { libc::geteuid() } {
            return refuse("owned by another user");
        }
        if meta.mode() & 0o777 != 0o700 {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        }
    }
    Ok(true)
}

/// Make `dir` ready: create it (owner-only on Unix) or verify it as above.
fn prepare_dir(dir: &Path) -> std::io::Result<()> {
    if verify_dir(dir)? {
        return Ok(());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
    }
    #[cfg(not(unix))]
    std::fs::create_dir_all(dir)?;
    // Re-check what is there now, in case something raced the creation.
    verify_dir(dir).map(|_| ())
}

/// Remove the regular files [`DocumentStore::write_temp_export`] left in
/// `dir`. Refuses a folder that is not a verified real directory, and never
/// follows a link: only regular files directly inside are removed. Returns
/// how many; a missing `dir` is zero.
pub fn clear_temp_dir(dir: &Path) -> std::io::Result<usize> {
    if !verify_dir(dir)? {
        return Ok(0);
    }
    let mut removed = 0;
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if std::fs::symlink_metadata(entry.path())?
            .file_type()
            .is_file()
        {
            std::fs::remove_file(entry.path())?;
            removed += 1;
        }
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;
    use crate::documents::settings::DEFAULT_CDN_ALLOWLIST;
    use crate::model::{DocumentAuthor, NewDocument, WriteOrigin, WriteSource};

    /// [`with_meta_csp`] without its leading byte order mark.
    fn unbom<S: AsRef<str>>(html: &str, hosts: &[S]) -> String {
        with_meta_csp(html, hosts)
            .strip_prefix(BOM)
            .unwrap()
            .to_string()
    }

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
        let out = unbom(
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
        let out = unbom(
            "<!doctype html><html><body>hi</body></html>",
            &["unpkg.com"],
        );
        assert!(out.starts_with("<!doctype html><html><meta http-equiv="));
        let out = unbom("<p>hi</p>", &["unpkg.com"]);
        assert!(out.starts_with("<meta http-equiv="));
        assert!(out.ends_with("<p>hi</p>"));
        let out = unbom("", &["unpkg.com"]);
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
            let out = unbom(html, DEFAULT_CDN_ALLOWLIST);
            let at = out.find("<meta http-equiv").unwrap();
            let script = out.find("<script").unwrap_or(usize::MAX);
            assert!(at <= script, "meta after script in {out}");
            assert!(out.starts_with("<meta http-equiv="), "{out}");
        }
        // A `>` inside a quoted attribute does not end the tag early.
        let out = unbom(
            r#"<html data-x="a>b"><head data-y=">"><title>t</title>"#,
            DEFAULT_CDN_ALLOWLIST,
        );
        assert!(out.starts_with(r#"<html data-x="a>b"><head data-y=">"><meta http-equiv="#));
        // A comment after `<html>` stops the walk there; the meta still
        // precedes everything the parser would treat as content.
        let out = unbom(
            "<!doctype html><html><!-- <head> --><head></head>",
            DEFAULT_CDN_ALLOWLIST,
        );
        assert!(out.starts_with("<!doctype html><html><meta http-equiv="));
        // Uppercase tags, and an existing byte order mark is not doubled.
        let out = unbom("\u{feff}<HTML><HEAD></HEAD>", DEFAULT_CDN_ALLOWLIST);
        assert!(out.starts_with("<HTML><HEAD><meta http-equiv="));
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
    fn inline_kit_replaces_the_first_kit_script_and_drops_the_rest() {
        let html = r#"<head><script src="claudette-doc://kit/blocks.js"></script></head><body><cd-callout kind="ask">x</cd-callout><SCRIPT src=" http://claudette-doc.localhost/kit/blocks.js "></SCRIPT><script src="https://unpkg.com/a.js"></script></body>"#;
        let out = inline_kit(html, "KIT();");
        assert_eq!(
            out,
            r#"<head><script data-claudette-kit>KIT();</script></head><body><cd-callout kind="ask">x</cd-callout><script src="https://unpkg.com/a.js"></script></body>"#
        );
    }

    #[test]
    fn inline_kit_matches_only_what_loads_in_the_app() {
        // The app's CSP source and handler match the URL exactly and the
        // module form never loads there, so export leaves these alone too.
        for html in [
            r#"<script type="module" src="claudette-doc://kit/blocks.js"></script>"#,
            r#"<script type=" Module " src="http://claudette-doc.localhost/kit/blocks.js"></script>"#,
            r#"<script src="CLAUDETTE-DOC://kit/blocks.js"></script>"#,
            r#"<script src="claudette-doc://KIT/blocks.js"></script>"#,
            r#"<script src="HTTP://claudette-doc.localhost/kit/blocks.js"></script>"#,
            r#"<script src="claudette-doc://kit/blocks.js?v=1"></script>"#,
        ] {
            assert_eq!(inline_kit(html, "KIT();"), html, "{html}");
        }
    }

    #[test]
    fn inline_kit_leaves_documents_without_the_kit_alone() {
        for html in [
            "<p>no kit</p>",
            r#"<script src="claudette-doc://kit/other.js"></script>"#,
            r#"<script>var u = "claudette-doc://kit/blocks.js";</script>"#,
            r#"<!-- <script src="claudette-doc://kit/blocks.js"></script> -->"#,
        ] {
            assert_eq!(inline_kit(html, "KIT();"), html);
        }
    }

    #[test]
    fn an_inlined_kit_cannot_close_its_script_early() {
        let out = inline_kit(
            r#"<script src="claudette-doc://kit/blocks.js"></script><p>after</p>"#,
            r#"a("</script><b>"); b("</SCRIPT>"); c("<!--");"#,
        );
        assert_eq!(
            out,
            r#"<script data-claudette-kit>a("<\/script><b>"); b("<\/SCRIPT>"); c("<\!--");</script><p>after</p>"#
        );
        let lower = out.to_ascii_lowercase();
        assert_eq!(lower.matches("</script").count(), 1);
        assert!(!lower.contains("<!--"));
    }

    #[test]
    fn exports_inline_the_kit_and_keep_a_valid_meta_policy() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_support::setup_db_with_workspace();
        let store = DocumentStore::new(&db, dir.path().join("docs"));
        let id = store
            .create(
                &NewDocument {
                    title: Some("Blocks".into()),
                    html: r#"<!doctype html><html><head><script src="claudette-doc://kit/blocks.js"></script></head><body><cd-callout kind="ask">x</cd-callout></body></html>"#.into(),
                    ..Default::default()
                },
                &WriteOrigin {
                    source: WriteSource::Mcp,
                    author: DocumentAuthor::default(),
                },
            )
            .unwrap()
            .document
            .id;
        let out = store
            .export_html_with_kit(&id, None, Some("KIT();"))
            .unwrap()
            .html;
        assert!(out.contains("<script data-claudette-kit>KIT();</script>"));
        assert!(!out.contains("claudette-doc://"));
        // The meta policy is the one every export carries: inline scripts
        // run, and no kit source is needed or present.
        assert!(out.contains(&meta()));
        assert!(meta().contains("script-src 'unsafe-inline'"));
        let path = store
            .write_temp_export_with_kit(&id, None, &dir.path().join("open"), Some("KIT();"))
            .unwrap();
        assert!(std::fs::read_to_string(path).unwrap().contains("KIT();"));
        // Without a kit the tag is left as written.
        let plain = store.export_html(&id, None).unwrap().html;
        assert!(plain.contains(r#"<script src="claudette-doc://kit/blocks.js"></script>"#));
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
    fn output_starts_with_exactly_one_bom_and_the_policy_precedes_the_content() {
        for html in [
            "<!doctype html><html><head></head><body>x</body></html>",
            "\u{feff}<!doctype html><html><head></head><body>x</body></html>",
            "<!doctype html><meta charset=\"iso-2022-jp\"><html><head></head></html>",
            "<p>x</p>",
        ] {
            let out = with_meta_csp(html, DEFAULT_CDN_ALLOWLIST);
            assert!(out.starts_with(BOM), "{out}");
            assert!(!out[BOM.len_utf8()..].starts_with(BOM), "{out}");
            assert_eq!(out.matches(BOM).count(), 1, "{out}");
            let policy = out.find("Content-Security-Policy").unwrap();
            for later in ["<meta charset", "<p>", "<body", "<head"] {
                if let Some(at) = out.find(later) {
                    assert!(
                        policy < at || later == "<head",
                        "{later} before policy in {out}"
                    );
                }
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn export_files_start_with_a_bom() {
        let dir = tempfile::tempdir().unwrap();
        let (db, id) = store_with_doc(&dir);
        let store = DocumentStore::new(&db, dir.path().join("docs"));
        assert!(store.export_html(&id, None).unwrap().html.starts_with(BOM));
        let path = store
            .write_temp_export(&id, None, &dir.path().join("out"))
            .unwrap();
        assert!(
            std::fs::read(path)
                .unwrap()
                .starts_with("\u{feff}".as_bytes())
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_export_folder_is_refused_and_its_target_is_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("elsewhere");
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("keep.txt"), "x").unwrap();
        let link = dir.path().join("export");
        std::os::unix::fs::symlink(&target, &link).unwrap();

        assert!(clear_temp_dir(&link).is_err());
        assert!(prepare_dir(&link).is_err());
        assert!(target.join("keep.txt").exists());
    }

    #[cfg(unix)]
    #[test]
    fn clearing_never_follows_a_link_inside_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("elsewhere");
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("keep.txt"), "x").unwrap();
        let out = dir.path().join("export");
        prepare_dir(&out).unwrap();
        std::fs::write(out.join("a.html"), "x").unwrap();
        std::os::unix::fs::symlink(&target, out.join("dirlink")).unwrap();
        std::os::unix::fs::symlink(target.join("keep.txt"), out.join("filelink")).unwrap();

        assert_eq!(clear_temp_dir(&out).unwrap(), 1);
        assert!(target.join("keep.txt").exists());
        assert!(std::fs::symlink_metadata(out.join("dirlink")).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn a_loose_export_folder_mode_is_corrected() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("export");
        std::fs::create_dir(&out).unwrap();
        std::fs::set_permissions(&out, std::fs::Permissions::from_mode(0o777)).unwrap();
        prepare_dir(&out).unwrap();
        let mode = std::fs::metadata(&out).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
    }

    #[test]
    fn export_folder_is_beside_the_documents_folder_not_inside_it() {
        let docs = crate::path::documents_dir();
        let out = export_dir();
        assert_eq!(out.parent(), docs.parent());
        assert!(!out.starts_with(&docs));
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
