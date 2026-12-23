//! What a document card shows, from one tool call. Everything here comes from the agent: it is only ever
//! drawn as text, and only a well-formed id reaches an open action.

use serde_json::{Map, Value};

use crate::views::chat::tool_groups::parse_mcp;

type Record = Map<String, Value>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Create,
    Edit,
    Replace,
}

fn card_tool(name: &str) -> Option<Tool> {
    match parse_mcp(name)? {
        ("claudette", "doc_create") => Some(Tool::Create),
        ("claudette", "doc_edit") => Some(Tool::Edit),
        ("claudette", "doc_replace") => Some(Tool::Replace),
        _ => None,
    }
}

enum Outcome {
    Pending,
    Ok(Record),
    Error {
        body: Record,
        code: String,
        message: String,
    },
    Unreadable,
}

fn record(text: &str) -> Option<Record> {
    match serde_json::from_str(text) {
        Ok(Value::Object(m)) => Some(m),
        _ => None,
    }
}

fn first_text(blocks: &[Value]) -> Option<String> {
    blocks.iter().find_map(|b| match b {
        Value::String(s) => Some(s.clone()),
        Value::Object(m) if m.get("type").and_then(Value::as_str) == Some("text") => {
            m.get("text").and_then(Value::as_str).map(str::to_owned)
        }
        _ => None,
    })
}

/// The first text block of a result, in any harness's wrapping.
fn first_block(result: &str) -> Option<String> {
    match serde_json::from_str::<Value>(result) {
        // ACP: plain text, blocks joined with newlines.
        Err(_) => Some(result.to_owned()),
        Ok(Value::String(s)) => Some(s),
        Ok(Value::Array(a)) => first_text(&a),
        Ok(Value::Object(m)) => {
            if let Some(Value::Array(a)) = m.get("content") {
                first_text(a)
            } else if m.get("error").is_some_and(Value::is_string) || m.contains_key("warnings") {
                Some(result.to_owned())
            } else {
                m.get("message").and_then(Value::as_str).map(str::to_owned)
            }
        }
        Ok(_) => None,
    }
}

fn outcome(result: &str) -> Outcome {
    if result.is_empty() {
        return Outcome::Pending;
    }
    let body = first_block(result)
        .and_then(|text| record(&text).or_else(|| record(text.split_once('\n')?.0)));
    let Some(body) = body else {
        return Outcome::Unreadable;
    };
    match body.get("error").and_then(Value::as_str) {
        Some(code) => Outcome::Error {
            code: code.to_owned(),
            message: string(Some(&body), "message").unwrap_or_default(),
            body,
        },
        None => Outcome::Ok(body),
    }
}

/// The one-line summary of a compact document tool row (`docCompactSummary`),
/// or `None` to keep the generic one.
pub fn row_summary(name: &str, result: &str) -> Option<String> {
    let ("claudette", tool) = parse_mcp(name)? else {
        return None;
    };
    if !tool.starts_with("doc_") {
        return None;
    }
    let tr = |key| crate::i18n::t("documents", key).to_owned();
    let tf = |key, name: &str, value: &dyn std::fmt::Display| {
        crate::i18n::tf("documents", key, &[(name, value)])
    };
    let line = |s: &str| {
        let line = s.split('\n').next().unwrap_or_default();
        match line.char_indices().nth(120) {
            Some(_) => format!("{}…", line.chars().take(119).collect::<String>()),
            None => line.to_owned(),
        }
    };
    let body = match outcome(result) {
        Outcome::Pending | Outcome::Unreadable => return None,
        Outcome::Error { code, message, .. } => {
            let message = Some(line(&message)).filter(|m| !m.is_empty());
            return Some(tf("chat.row_failed", "message", &message.unwrap_or(code)));
        }
        Outcome::Ok(body) => body,
    };
    let titled = |rest: String| match string(Some(&body), "title").filter(|t| !t.is_empty()) {
        Some(title) => format!("{} · {rest}", line(&title)),
        None => rest,
    };
    let count = |key| body.get(key).and_then(Value::as_array).map_or(0, Vec::len);
    Some(match tool {
        "doc_search" => match int(Some(&body), "count").unwrap_or(0) {
            0 => tr("chat.row_search_none"),
            n => {
                let hits = tf("chat.row_search_hits", "count", &n);
                let first = body
                    .get("results")
                    .and_then(|r| r.get(0)?.get("title")?.as_str());
                match first {
                    Some(title) => format!("{hits} · {}", line(title)),
                    None => hits,
                }
            }
        },
        "doc_guide" => tr("chat.row_guide"),
        "doc_get" => {
            let version = int(Some(&body), "version").map_or("?".into(), |v| v.to_string());
            titled(tf("chat.version", "version", &version))
        }
        "doc_versions" => tf("chat.row_versions", "count", &count("versions")),
        "doc_update_meta" => titled(tr("chat.row_meta_saved")),
        _ => return None,
    })
}

fn string(r: Option<&Record>, key: &str) -> Option<String> {
    r?.get(key)?.as_str().map(str::to_owned)
}

fn int(r: Option<&Record>, key: &str) -> Option<u32> {
    u32::try_from(r?.get(key)?.as_u64()?).ok()
}

fn version(r: Option<&Record>, key: &str) -> Option<u32> {
    int(r, key).filter(|v| *v >= 1)
}

fn document_id(id: Option<String>) -> Option<String> {
    id.filter(|s| {
        s.len() == 36
            && s.bytes().enumerate().all(|(i, b)| match i {
                8 | 13 | 18 | 23 => b == b'-',
                _ => b.is_ascii_hexdigit(),
            })
    })
}

/// Longest title or id read from input that is still streaming.
const PARTIAL_MAX: usize = 400;

/// A string field from JSON that may be incomplete: its closed value, or
/// `None`. Never parses the whole input.
fn partial(json: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let mut from = 0;
    while let Some(at) = json[from..].find(&needle) {
        from += at + needle.len();
        let Some(rest) = json[from..].trim_start().strip_prefix(':') else {
            continue;
        };
        let Some(rest) = rest.trim_start().strip_prefix('"') else {
            continue;
        };
        let mut escaped = false;
        for (i, c) in rest.char_indices().take(PARTIAL_MAX + 1) {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                return serde_json::from_str(&format!("\"{}\"", &rest[..i])).ok();
            }
        }
    }
    None
}

#[derive(Debug, Clone, PartialEq)]
pub struct Warning {
    pub message: String,
    pub host: Option<String>,
}

/// Only a `blocked_*_host` warning blocks; the rest are quiet notes.
fn warnings(body: &Record) -> (Vec<Warning>, Vec<Warning>) {
    let (mut blocked, mut notes) = (Vec::new(), Vec::new());
    for entry in body
        .get("warnings")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let entry = entry.as_object();
        let Some(message) = string(entry, "message").filter(|m| !m.is_empty()) else {
            continue;
        };
        let code = string(entry, "code").unwrap_or_default();
        let warning = Warning {
            message,
            host: string(entry, "host"),
        };
        match code
            .strip_prefix("blocked_")
            .and_then(|c| c.strip_suffix("_host"))
        {
            Some(kind) if !kind.is_empty() => blocked.push(warning),
            _ => notes.push(warning),
        }
    }
    (blocked, notes)
}

/// Display names of the scripts the HTML loads from the network.
fn libraries(html: &str) -> Vec<String> {
    let mut end = html.len().min(256 * 1024);
    while !html.is_char_boundary(end) {
        end -= 1;
    }
    let lower = html[..end].to_ascii_lowercase();
    let mut names = Vec::new();
    for (at, _) in lower.match_indices("<script") {
        if names.len() == 4 {
            break;
        }
        // One bounded tag.
        let mut stop = (at + 2000).min(lower.len());
        while !lower.is_char_boundary(stop) {
            stop -= 1;
        }
        let tag_end = lower[at + 1..stop]
            .find(['>', '<'])
            .map_or(stop, |i| at + 1 + i);
        if let Some(name) = src_of(&html[at..tag_end]).and_then(library_name)
            && !names.contains(&name)
        {
            names.push(name);
        }
    }
    names
}

fn src_of(tag: &str) -> Option<&str> {
    let lower = tag.to_ascii_lowercase();
    let at = lower.match_indices("src").find(|(i, _)| {
        lower[..*i].ends_with(|c: char| c.is_ascii_whitespace())
            && lower[i + 3..].trim_start().starts_with('=')
    })?;
    let value = tag[at.0 + 3..].trim_start().strip_prefix('=')?.trim_start();
    match value.chars().next()? {
        q @ ('"' | '\'') => value[1..].split(q).next(),
        _ => value.split(|c: char| c.is_ascii_whitespace()).next(),
    }
}

/// `name@1.2` → `name`, keeping a leading scope's `@`.
fn unversioned(name: &str) -> &str {
    match name.char_indices().skip(1).find(|(_, c)| *c == '@') {
        Some((i, _)) => &name[..i],
        None => name,
    }
}

/// `plotly-2.27.0.min.js` → `plotly`.
fn file_stem(file: &str) -> &str {
    let stem = file
        .strip_suffix(".js")
        .or_else(|| file.strip_suffix(".mjs"))
        .map_or(file, |s| s.strip_suffix(".min").unwrap_or(s));
    for (i, c) in stem.char_indices() {
        if matches!(c, '-' | '@' | '.') {
            let v = stem[i + 1..].trim_start_matches(['v', 'V']);
            if !v.is_empty()
                && v.split('.')
                    .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
            {
                return &stem[..i];
            }
        }
    }
    stem
}

fn library_name(src: &str) -> Option<String> {
    let rest = src
        .strip_prefix("https://")
        .or_else(|| src.strip_prefix("http://"))?;
    let rest = rest.split(['?', '#']).next()?;
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    let package = |p: &[&str]| -> Option<String> {
        let first = *p.first()?;
        let name = match p.get(1) {
            Some(second) if first.starts_with('@') => format!("{first}/{second}"),
            _ => first.to_owned(),
        };
        Some(unversioned(&name).to_owned())
    };
    let name = match (host, parts.first().copied()) {
        ("cdn.jsdelivr.net", Some("npm")) => package(&parts[1..]),
        ("cdn.jsdelivr.net", Some("gh")) => parts.get(2).map(|p| unversioned(p).to_owned()),
        ("unpkg.com", _) => package(&parts),
        ("cdnjs.cloudflare.com", Some("ajax")) if parts.get(1) == Some(&"libs") => {
            parts.get(2).map(|p| (*p).to_owned())
        }
        _ => Some(parts.last().map_or(host, |f| file_stem(f)).to_owned()),
    }?;
    (!name.is_empty()).then(|| name.chars().take(60).collect())
}

#[derive(Debug, Clone, PartialEq)]
pub enum Card {
    Writing {
        title: Option<String>,
        id: Option<String>,
        /// Bytes of input received, only while the input is still streaming.
        streamed: Option<u64>,
    },
    Published {
        id: Option<String>,
        version: Option<u32>,
        title: Option<String>,
        description: Option<String>,
        size: Option<u64>,
        libraries: Vec<String>,
        warnings: Vec<Warning>,
        notes: Vec<Warning>,
    },
    Revision {
        id: Option<String>,
        from: Option<u32>,
        version: Option<u32>,
        title: Option<String>,
        /// Lines added and removed.
        churn: Option<(u32, u32)>,
        summary: Option<String>,
        warnings: Vec<Warning>,
        notes: Vec<Warning>,
    },
    Conflict {
        id: Option<String>,
        stale: Option<u32>,
        current: Option<u32>,
    },
    Failed {
        id: Option<String>,
        title: Option<String>,
        message: String,
    },
}

/// The card for a call, or `None` for the ordinary tool row: not a card
/// tool, a result of an unknown shape, or none once the turn has ended.
pub fn card(name: &str, input_json: &str, result: &str, live: bool) -> Option<Card> {
    let tool = card_tool(name)?;
    let input = record(input_json);
    let input_field = |key| string(input.as_ref(), key).or_else(|| partial(input_json, key));
    let input_id = document_id(input_field("id"));
    let input_title = input_field("title");
    let body = match outcome(result) {
        Outcome::Pending => {
            return live.then(|| Card::Writing {
                title: input_title,
                id: input_id,
                streamed: (input.is_none() && !input_json.is_empty())
                    .then_some(input_json.len() as u64),
            });
        }
        Outcome::Unreadable => return None,
        Outcome::Error {
            body,
            code,
            message,
        } => {
            return Some(if code == "version_conflict" && tool != Tool::Create {
                Card::Conflict {
                    id: input_id,
                    stale: int(Some(&body), "base_version")
                        .or_else(|| int(input.as_ref(), "base_version")),
                    current: int(Some(&body), "current_version"),
                }
            } else {
                Card::Failed {
                    id: input_id,
                    title: input_title,
                    message,
                }
            });
        }
        Outcome::Ok(body) => body,
    };
    let id = document_id(string(Some(&body), "id")).or(input_id);
    let new = version(Some(&body), "version");
    let title = string(Some(&body), "title").or(input_title);
    let (warnings, notes) = warnings(&body);
    if tool == Tool::Create {
        let html = string(input.as_ref(), "html");
        return Some(Card::Published {
            id,
            version: new,
            title,
            description: string(input.as_ref(), "description"),
            size: html.as_ref().map(|h| h.len() as u64),
            libraries: html.as_deref().map(libraries).unwrap_or_default(),
            warnings,
            notes,
        });
    }
    let diff = body.get("diff_from_previous").and_then(Value::as_object);
    Some(Card::Revision {
        id,
        from: version(input.as_ref(), "base_version")
            .or_else(|| new.filter(|v| *v > 1).map(|v| v - 1)),
        version: new,
        title,
        churn: int(diff, "added").zip(int(diff, "removed")),
        summary: string(input.as_ref(), "change_summary"),
        warnings,
        notes,
    })
}

/// The later save that retried a refused edit: `(based on, saved as)`.
/// `calls` are `(tool use id, name, input, result)` in transcript order.
pub fn conflict_retry<'a>(
    calls: impl Iterator<Item = (&'a str, &'a str, &'a str, &'a str)>,
    conflict: &str,
    document: &str,
) -> Option<(u32, u32)> {
    calls
        .skip_while(|c| c.0 != conflict)
        .skip(1)
        .find_map(|(_, name, input_json, result)| {
            if card_tool(name)? == Tool::Create {
                return None;
            }
            let Outcome::Ok(body) = outcome(result) else {
                return None;
            };
            let input = record(input_json);
            let id = string(Some(&body), "id").or_else(|| string(input.as_ref(), "id"));
            if id.as_deref() != Some(document) {
                return None;
            }
            let to = version(Some(&body), "version")?;
            let from =
                version(input.as_ref(), "base_version").or_else(|| (to > 1).then(|| to - 1))?;
            Some((from, to))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ID: &str = "3f0e6c1a-0000-4000-8000-000000000001";
    const CREATE: &str = "mcp__claudette__doc_create";
    const EDIT: &str = "mcp__claudette__doc_edit";

    fn wrapped(body: Value) -> String {
        json!([{ "type": "text", "text": body.to_string() }]).to_string()
    }

    #[test]
    fn a_call_is_writing_only_while_the_turn_runs() {
        let input = r#"{"title": "Plan \"B\"", "html": "<h1>unfin"#;
        assert_eq!(
            card(CREATE, input, "", true),
            Some(Card::Writing {
                title: Some("Plan \"B\"".into()),
                id: None,
                streamed: Some(input.len() as u64),
            })
        );
        assert_eq!(card(CREATE, input, "", false), None);
        assert_eq!(card("mcp__claudette__doc_get", "{}", "", true), None);
        assert_eq!(card(CREATE, "{}", r#"{"status":"completed"}"#, false), None);
    }

    #[test]
    fn published_revision_and_conflict_in_every_wrapping() {
        let html = r#"<script src="https://cdn.jsdelivr.net/npm/chart.js@4"></script>
            <script defer src='https://x.test/js/plotly-2.27.0.min.js'></script>"#;
        let body = json!({ "id": ID, "version": 1, "title": "T", "warnings": [
            { "code": "blocked_script_host", "message": "blocked", "host": "x.test" },
            { "code": "no_viewport", "message": "note" },
        ]});
        let Some(Card::Published {
            libraries,
            warnings,
            notes,
            version,
            ..
        }) = card(
            CREATE,
            &json!({ "html": html }).to_string(),
            &wrapped(body),
            false,
        )
        else {
            panic!("published");
        };
        assert_eq!(libraries, ["chart.js", "plotly"]);
        assert_eq!((warnings.len(), notes.len(), version), (1, 1, Some(1)));

        // Codex's result object.
        let codex = json!({ "content": [{ "type": "text", "text": json!({
            "id": ID, "version": 3, "diff_from_previous": { "added": 4, "removed": 1 } })
            .to_string() }] });
        let input = json!({ "id": ID, "base_version": 2 }).to_string();
        let Some(Card::Revision { from, churn, .. }) =
            card(EDIT, &input, &codex.to_string(), false)
        else {
            panic!("revision");
        };
        assert_eq!((from, churn), (Some(2), Some((4, 1))));

        // ACP: the compact body is the first line.
        let acp = format!(
            "{}\nmore",
            json!({ "error": "version_conflict", "message": "m", "current_version": 5 })
        );
        assert_eq!(
            card("mcp_claudette_doc_replace", &input, &acp, false),
            Some(Card::Conflict {
                id: Some(ID.into()),
                stale: Some(2),
                current: Some(5),
            })
        );
    }

    #[test]
    fn the_retry_is_the_next_saved_edit_of_the_same_document() {
        let ok = wrapped(json!({ "id": ID, "version": 6 }));
        let input = json!({ "id": ID, "base_version": 5 }).to_string();
        let calls = [("a", EDIT, "{}", ""), ("b", EDIT, &input, &ok)];
        assert_eq!(conflict_retry(calls.into_iter(), "a", ID), Some((5, 6)));
        assert_eq!(conflict_retry(calls.into_iter(), "b", ID), None);
    }

    #[test]
    fn compact_document_rows_say_what_came_back() {
        let row = |tool: &str, body: &str| {
            let blocks = serde_json::json!([{ "type": "text", "text": body }]).to_string();
            row_summary(&format!("mcp__claudette__{tool}"), &blocks)
        };
        let hits = r#"{"count":2,"results":[{"title":"Plan"}]}"#;
        assert_eq!(row("doc_search", hits).as_deref(), Some("2 hits · Plan"));
        assert_eq!(
            row("doc_search", r#"{"count":0}"#).as_deref(),
            Some("No documents found")
        );
        assert_eq!(
            row("doc_guide", "{}").as_deref(),
            Some("Theme and allowlist")
        );
        assert_eq!(
            row("doc_versions", r#"{"versions":[{}]}"#).as_deref(),
            Some("1 version")
        );
        assert_eq!(
            row("doc_update_meta", r#"{"title":"Plan"}"#).as_deref(),
            Some("Plan · details saved")
        );
        let failed = r#"{"error":"not_found","message":"No such document.\nmore"}"#;
        assert_eq!(
            row("doc_get", failed).as_deref(),
            Some("Failed: No such document.")
        );
        assert_eq!(row_summary("mcp__claudette__doc_get", ""), None);
        assert_eq!(row_summary("Read", "{}"), None);
    }
}
