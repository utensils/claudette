//! `claudette doc …` — publish and search HTML documents.
//!
//! A CLI for anything that can run a shell, writing to the same store under
//! the same rules as an agent's `doc_*` tools. Limits, warnings and version
//! conflicts are the app's; this file reads the file, calls IPC and prints.
//! Local only: paired remote devices cannot reach `doc.*`.

use std::error::Error;
use std::path::{Path, PathBuf};

use clap::Subcommand;
use claudette::documents::rules::MAX_HTML_BYTES;
use serde_json::{Value, json};

use crate::{discovery, ipc, output};

#[derive(Subcommand)]
pub enum Action {
    /// Publish an HTML file as a document: version 1 of a new one, or a new
    /// version of an existing one with --id.
    #[command(long_about = "Publish an HTML file as a document in Claudette.\n\n\
        Without --id this creates a new document (version 1). With --id the \
        file replaces that document's HTML as a new version, on top of \
        whatever version is current. Add --base-version N to replace only if \
        N is still current; otherwise nothing is saved, the versions written \
        since are listed with the +added \u{2212}removed line change, and the \
        command exits non-zero.\n\n\
        The file must be UTF-8 text of at most 5,000,000 bytes. Prints the \
        id, version and claudette-doc:// URL, then any warnings (for example \
        a script loaded from a host the document sandbox will block), one \
        per line. With --json, prints the result object instead.\n\n\
        Fails with a clear message while documents are switched off in \
        Settings or unavailable on this platform.\n\n\
        Examples:\n  \
        claudette doc publish report.html --title \"Nightly flake report\" --tag ci\n  \
        claudette doc publish report.html --id <id> --summary \"Tuesday run\"")]
    Publish {
        /// HTML file to publish.
        file: PathBuf,
        /// Existing document id: publish a new version of it. Without it a
        /// new document is created.
        #[arg(long)]
        id: Option<String>,
        /// Title (up to 200 characters). Defaults to the HTML <title>.
        /// New documents only.
        #[arg(long, conflicts_with = "id")]
        title: Option<String>,
        /// Description (up to 2000 characters). New documents only.
        #[arg(long, conflicts_with = "id")]
        description: Option<String>,
        /// Tag (up to 40 characters); repeat for several. New documents only.
        #[arg(long = "tag", conflicts_with = "id")]
        tags: Vec<String>,
        /// Change summary for this version (up to 255 characters).
        #[arg(long)]
        summary: Option<String>,
        /// Replace only if this is still the current version (needs --id).
        #[arg(long, requires = "id", value_name = "N")]
        base_version: Option<u32>,
    },
    /// Search documents by title, description, tags and text.
    #[command(
        long_about = "Search documents across every repository and workspace.\n\n\
        QUERY words match the title, description, tags and the document's \
        visible text; the last word also matches as a prefix. Without a \
        QUERY, lists the most recently updated documents. --tag keeps only \
        documents with every tag given. Prints one line per document: id, \
        current version, title, tags. With --json, prints the result \
        object. Works while publishing is switched off in Settings.\n\n\
        Example:\n  \
        claudette doc search flake --tag ci --json"
    )]
    Search {
        /// Words to search for.
        query: Option<String>,
        /// Only documents with this tag; repeat to require several.
        #[arg(long = "tag")]
        tags: Vec<String>,
    },
}

pub async fn run(action: Action, json: bool) -> Result<(), Box<dyn Error>> {
    match action {
        Action::Publish {
            file,
            id,
            title,
            description,
            tags,
            summary,
            base_version,
        } => {
            // Read the file before looking for the app, so a bad path is
            // reported as that and not as "open the app first".
            let html = read_html(&file)?;
            let info = discovery::read_app_info()?;
            let params = json!({
                "html": html,
                "id": id,
                "title": title,
                "description": description,
                "tags": tags,
                "summary": summary,
                "base_version": base_version,
                "cwd": std::env::current_dir().ok().map(|p| p.display().to_string()),
            });
            let value = ipc::call(&info, "doc.publish", params)
                .await
                .map_err(|e| render_error(e, json))?;
            if json {
                output::print_json(&value)?;
            } else {
                print!("{}", render_published(&value));
            }
        }
        Action::Search { query, tags } => {
            let info = discovery::read_app_info()?;
            let params = json!({ "query": query, "tags": tags });
            let value = ipc::call(&info, "doc.search", params)
                .await
                .map_err(|e| render_error(e, json))?;
            if json {
                output::print_json(&value)?;
            } else {
                print!("{}", render_hits(&value));
            }
        }
    }
    Ok(())
}

/// Read `path` as UTF-8 text within the size limit; every failure is one
/// line naming the file.
fn read_html(path: &Path) -> Result<String, String> {
    let name = path.display();
    let meta =
        std::fs::metadata(path).map_err(|e| format!("cannot read {name}: {}", io_reason(&e)))?;
    if !meta.is_file() {
        return Err(format!("cannot read {name}: not a file"));
    }
    if meta.len() > MAX_HTML_BYTES as u64 {
        return Err(format!(
            "{name} is {} bytes; documents are limited to {MAX_HTML_BYTES} bytes",
            meta.len()
        ));
    }
    let bytes =
        std::fs::read(path).map_err(|e| format!("cannot read {name}: {}", io_reason(&e)))?;
    // Re-check: the file may have grown between the stat and the read.
    if bytes.len() > MAX_HTML_BYTES {
        return Err(format!(
            "{name} is {} bytes; documents are limited to {MAX_HTML_BYTES} bytes",
            bytes.len()
        ));
    }
    String::from_utf8(bytes).map_err(|_| format!("{name} is not valid UTF-8 text"))
}

fn io_reason(e: &std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::NotFound => "no such file".into(),
        std::io::ErrorKind::PermissionDenied => "permission denied".into(),
        _ => e.to_string(),
    }
}

/// `published <id> v<n> · claudette-doc://<id>/v<n>`, then one warning per
/// line.
fn render_published(value: &Value) -> String {
    let s = |k: &str| value.get(k).and_then(Value::as_str).unwrap_or("?");
    let version = value.get("version").and_then(Value::as_u64).unwrap_or(0);
    let mut out = format!("published {} v{version} \u{b7} {}\n", s("id"), s("url"));
    for w in value
        .get("warnings")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let message = w.get("message").and_then(Value::as_str).unwrap_or("?");
        out.push_str(&format!("warning: {message}\n"));
    }
    out
}

fn render_hits(value: &Value) -> String {
    let Some(results) = value.get("results").and_then(Value::as_array) else {
        return "(unexpected response shape; try --json)\n".into();
    };
    if results.is_empty() {
        return "no documents\n".into();
    }
    let mut out = String::new();
    for r in results {
        let s = |k: &str| r.get(k).and_then(Value::as_str).unwrap_or("?");
        let version = r
            .get("current_version")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let tags: Vec<&str> = r
            .get("tags")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        out.push_str(&format!("{}  v{version}  {}", s("id"), s("title")));
        if !tags.is_empty() {
            out.push_str(&format!("  [{}]", tags.join(", ")));
        }
        out.push('\n');
    }
    out
}

/// Turn an IPC failure into the text `error:` prints. The app sends the
/// store's JSON error body; a conflict lists what changed. With `--json`
/// the body is passed through as is.
fn render_error(e: ipc::CallError, json: bool) -> Box<dyn Error> {
    let ipc::CallError::Server(err) = &e else {
        return Box::new(e);
    };
    let Ok(body) = serde_json::from_str::<Value>(&err.message) else {
        return Box::new(e);
    };
    if json {
        return err.message.clone().into();
    }
    let Some(message) = body.get("message").and_then(Value::as_str) else {
        return Box::new(e);
    };
    let mut out = message.to_string();
    if body.get("error").and_then(Value::as_str) == Some("version_conflict") {
        for c in body
            .get("changes_since")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let n = c.get("number").and_then(Value::as_u64).unwrap_or(0);
            let source = c.get("source").and_then(Value::as_str).unwrap_or("?");
            let by = c
                .pointer("/author/harness")
                .and_then(Value::as_str)
                .unwrap_or("user");
            out.push_str(&format!("\n  v{n} ({source}, {by})"));
            if let Some(summary) = c.get("change_summary").and_then(Value::as_str) {
                out.push_str(&format!(": {summary}"));
            }
        }
        if let Some(diff) = body.get("diff_summary").and_then(Value::as_str) {
            out.push_str(&format!("\n  lines changed since your base: {diff}"));
        }
        if let Some(n) = body.get("current_version").and_then(Value::as_u64) {
            out.push_str(&format!(
                "\n  retry without --base-version, or with --base-version {n}"
            ));
        }
    }
    out.into()
}

#[cfg(test)]
mod tests;
