//! `claudette doc …` — publish and search HTML documents, and set their
//! status and metadata.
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
        Nothing is saved, and the command exits non-zero, when the HTML holds \
        what looks like a secret (an API key, token or private key, or a \
        value from the workspace's .env files); the error names the kind and \
        the line, never the value.\n\n\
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
        With --decisions, searches the decision blocks (cd-decision) of \
        every document's current version instead, newest first: QUERY words \
        must each appear in the decision, its reasons, the rejected options \
        or the revisit-if text. --status keeps decisions in documents with \
        that status. Prints one line per decision: date, document status, \
        the decision, then the document's title and id (and what superseded \
        it).\n\n\
        Examples:\n  \
        claudette doc search flake --tag ci --json\n  \
        claudette doc search --decisions sqlite --status accepted"
    )]
    Search {
        /// Words to search for.
        query: Option<String>,
        /// Only documents with this tag; repeat to require several.
        #[arg(long = "tag")]
        tags: Vec<String>,
        /// Search decision blocks instead of documents.
        #[arg(long)]
        decisions: bool,
        /// With --decisions: only decisions in documents with this status.
        #[arg(
            long,
            requires = "decisions",
            value_parser = ["draft", "in-review", "accepted", "superseded"]
        )]
        status: Option<String>,
    },
    /// Set a document's status and metadata without a new version.
    #[command(
        long_about = "Set a document's status and metadata. Creates no new version.\n\n\
        --status takes draft or in-review. Asking for accepted records it as \
        proposed (proposed_status = accepted) and leaves the status alone: \
        only the user accepts a document, from the viewer in the app. \
        superseded is never settable, and an accepted or superseded \
        document's status cannot be changed.\n\n\
        --reviewer and --link replace the whole list; repeat them for \
        several (at most 10 each). A link is kind:target[:label], where kind \
        is document (a document id), workspace (a path relative to the \
        workspace) or url (an https:// address). The label is whatever \
        follows the last colon, unless that looks like a port or the \
        :// of a URL. An empty --author, --for or --supersedes clears it; \
        --clear-reviewers and --clear-links empty those lists.\n\n\
        Examples:\n  \
        claudette doc meta <id> --status in-review --reviewer Sam\n  \
        claudette doc meta <id> --link url:https://example.com/spec:Spec --supersedes <old-id>"
    )]
    Meta(MetaArgs),
}

/// `claudette doc meta` flags.
#[derive(clap::Args)]
pub struct MetaArgs {
    /// The document's id.
    pub id: String,
    /// draft or in-review; accepted only proposes acceptance.
    #[arg(long, value_parser = ["draft", "in-review", "accepted", "superseded"])]
    pub status: Option<String>,
    /// Who wrote it, if not the harness (up to 80 characters).
    #[arg(long)]
    pub author: Option<String>,
    /// Who it is for (up to 200 characters).
    #[arg(long = "for", value_name = "AUDIENCE")]
    pub audience: Option<String>,
    /// Reviewer; repeat for several. Replaces the list.
    #[arg(long = "reviewer", conflicts_with = "clear_reviewers")]
    pub reviewers: Vec<String>,
    /// Remove every reviewer.
    #[arg(long)]
    pub clear_reviewers: bool,
    /// kind:target[:label]; repeat for several. Replaces the list.
    #[arg(
        long = "link",
        value_name = "KIND:TARGET[:LABEL]",
        value_parser = parse_link,
        conflicts_with = "clear_links"
    )]
    pub links: Vec<Value>,
    /// Remove every link.
    #[arg(long)]
    pub clear_links: bool,
    /// Id of the document this one replaces once the user accepts it.
    #[arg(long, value_name = "ID")]
    pub supersedes: Option<String>,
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
        Action::Search {
            query,
            tags,
            decisions: true,
            status,
        } => {
            let info = discovery::read_app_info()?;
            let params = json!({ "query": query, "tags": tags, "status": status });
            let value = ipc::call(&info, "doc.decisions", params)
                .await
                .map_err(|e| render_decisions_error(e, json))?;
            if json {
                output::print_json(&value)?;
            } else {
                print!("{}", render_decisions(&value));
            }
        }
        Action::Search {
            query,
            tags,
            decisions: false,
            ..
        } => {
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
        Action::Meta(args) => {
            let params = meta_params(&args);
            let info = discovery::read_app_info()?;
            let value = ipc::call(&info, "doc.meta", params)
                .await
                .map_err(|e| render_error(e, json))?;
            if json {
                output::print_json(&value)?;
            } else {
                print!("{}", render_meta(&value));
            }
        }
    }
    Ok(())
}

/// The `doc.meta` params. Fields not given are left out, so they stay as
/// they are; a repeated flag given at least once replaces its list, and a
/// `--clear-*` flag sends an empty one.
fn meta_params(a: &MetaArgs) -> Value {
    let mut p = serde_json::Map::new();
    p.insert("id".into(), json!(a.id));
    let mut put = |k: &str, v: Option<Value>| {
        if let Some(v) = v {
            p.insert(k.into(), v);
        }
    };
    let list = |items: Value, given: bool, clear: bool| (given || clear).then_some(items);
    put("status", a.status.clone().map(Value::from));
    put("author", a.author.clone().map(Value::from));
    put("for", a.audience.clone().map(Value::from));
    put(
        "reviewers",
        list(
            json!(a.reviewers),
            !a.reviewers.is_empty(),
            a.clear_reviewers,
        ),
    );
    put(
        "links",
        list(json!(a.links), !a.links.is_empty(), a.clear_links),
    );
    put("supersedes", a.supersedes.clone().map(Value::from));
    Value::Object(p)
}

/// `kind:target[:label]`. The label is what follows the last colon, unless
/// that is the `//` of a URL or a port (`:8080`, `:8080/path`), which stay
/// in the target.
fn parse_link(s: &str) -> Result<Value, String> {
    let (kind, rest) = s
        .split_once(':')
        .ok_or_else(|| format!("{s:?}: expected kind:target[:label]"))?;
    if !matches!(kind, "document" | "workspace" | "url") {
        return Err(format!(
            "{kind:?}: the link kind must be document, workspace or url"
        ));
    }
    let (target, label) = match rest.rsplit_once(':') {
        Some((t, l)) if !t.is_empty() && !l.starts_with("//") && !is_port(l) => (t, Some(l)),
        _ => (rest, None),
    };
    if target.is_empty() {
        return Err(format!("{s:?}: the link needs a target"));
    }
    let mut v = json!({ "kind": kind, "target": target });
    if let Some(l) = label.filter(|l| !l.is_empty()) {
        v["label"] = json!(l);
    }
    Ok(v)
}

fn is_port(s: &str) -> bool {
    let digits = s.split('/').next().unwrap_or("");
    !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit())
}

/// `updated <id> · <status>`, then the notice and the proposal, if any.
fn render_meta(value: &Value) -> String {
    let s = |k: &str| value.get(k).and_then(Value::as_str);
    let mut out = format!(
        "updated {} \u{b7} {}\n",
        s("id").unwrap_or("?"),
        s("status").unwrap_or("?")
    );
    if let Some(p) = s("proposed_status") {
        out.push_str(&format!("proposed: {p}\n"));
    }
    if let Some(n) = s("notice") {
        out.push_str(&format!("note: {n}\n"));
    }
    out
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
    if value.get("returned_to_review").and_then(Value::as_bool) == Some(true) {
        out.push_str(
            "note: the document was accepted; this version returned it to in-review, and the \
             user must accept it again\n",
        );
    }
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

/// One line per decision: `<date>  <status>  <decided>  · <title> (<id>)`,
/// plus `superseded by <title> (<id>)` when it was.
fn render_decisions(value: &Value) -> String {
    let Some(results) = value.get("results").and_then(Value::as_array) else {
        return "(unexpected response shape; try --json)\n".into();
    };
    if results.is_empty() {
        return "no decisions\n".into();
    }
    let mut out = String::new();
    for r in results {
        let s = |p: &str| r.pointer(p).and_then(Value::as_str).unwrap_or("?");
        let date = s("/written_at").get(..10).unwrap_or("?");
        out.push_str(&format!(
            "{date}  {}  {}  \u{b7} {} ({})",
            s("/status"),
            s("/decided"),
            s("/document/title"),
            s("/document/id")
        ));
        if r.get("superseded_by").is_some_and(|v| !v.is_null()) {
            out.push_str(&format!(
                "  \u{b7} superseded by {} ({})",
                s("/superseded_by/title"),
                s("/superseded_by/id")
            ));
        }
        out.push('\n');
    }
    out
}

/// [`render_error`], plus a hint when the app predates `doc.decisions`.
fn render_decisions_error(e: ipc::CallError, json: bool) -> Box<dyn Error> {
    if let ipc::CallError::Server(err) = &e
        && err.message.contains("Unknown method: doc.decisions")
    {
        return format!(
            "{}. This version of the Claudette app cannot search decisions; update the \
             Claudette app.",
            err.message
        )
        .into();
    }
    render_error(e, json)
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
    if body.get("error").and_then(Value::as_str) == Some("secret_detected")
        && let Some(hint) = body.get("hint").and_then(Value::as_str)
    {
        out.push_str(&format!("\n  {hint}"));
    }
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
