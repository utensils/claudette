//! What an agent did, one entry per tool call, cut down to what its card
//! shows. A call's
//! input and response can hold whole files, so neither is kept.
use std::sync::Arc;

use serde_json::Value;

use super::edits::{self, Edits};
use crate::views::chat::tool_text;

/// Longest text kept from one call.
const MAX_TEXT: usize = 2000;
/// `SPARKLINE_BINS`.
pub const BINS: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Running,
    Done,
    Failed,
}

/// Files an editing call changed, without their contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub path: String,
    pub files: usize,
    pub added: usize,
    pub removed: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub id: String,
    pub tool: String,
    pub outcome: Outcome,
    /// Epoch milliseconds.
    pub started: Option<i64>,
    pub ended: Option<i64>,
    pub summary: String,
    /// What the tool acted on, one line.
    pub target: String,
    pub change: Option<Change>,
}

pub fn millis(ts: &str) -> Option<i64> {
    let at = chrono::DateTime::parse_from_rfc3339(ts).ok()?;
    Some(at.timestamp_millis())
}

/// At most `max` characters, ending in an ellipsis when cut.
pub fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let kept: String = text.chars().take(max.saturating_sub(1).max(1)).collect();
    format!("{}…", kept.trim_end())
}

fn first_line(text: &str) -> &str {
    let mut lines = text.lines().map(str::trim);
    lines.find(|l| !l.is_empty()).unwrap_or_default()
}

/// `rawTarget`.
fn target(tool: &str, input: &Value) -> String {
    let get = |key: &str| input[key].as_str().map(str::trim).unwrap_or_default();
    let or = |a: &str, b: &str| get(if get(a).is_empty() { b } else { a }).to_owned();
    match tool {
        "Bash" => first_line(get("command")).to_owned(),
        "Read" => {
            let path = or("file_path", "path");
            match input["offset"].as_u64().filter(|n| *n > 0) {
                Some(line) if !path.is_empty() => format!("{path}:{line}"),
                _ => path,
            }
        }
        "Grep" => match (get("pattern"), or("path", "glob")) {
            ("", _) => String::new(),
            (pattern, place) => format!("\"{pattern}\" {place}").trim_end().to_owned(),
        },
        "Glob" => format!("{} {}", get("pattern"), get("path"))
            .trim()
            .to_owned(),
        "Edit" | "MultiEdit" | "Write" => get("file_path").to_owned(),
        "NotebookEdit" => get("notebook_path").to_owned(),
        "WebFetch" => get("url").to_owned(),
        "WebSearch" => get("query").to_owned(),
        _ => first_line(&tool_text::summary(tool, input)).to_owned(),
    }
}

fn preview(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

impl Step {
    /// From one entry of `agent_tool_calls_json`.
    pub fn read(call: &Value) -> Option<Self> {
        let tool = call["toolName"].as_str()?;
        let input = &call["input"];
        let mut summary = tool_text::summary(tool, input);
        if summary.is_empty() {
            summary = match call["error"].as_str().filter(|e| !e.is_empty()) {
                Some(error) => error.to_owned(),
                None if input.is_null() => preview(&call["response"]),
                None => preview(input),
            };
        }
        let change = Edits::merge(edits::of(tool, input)).and_then(|e| {
            Some(Change {
                path: e.files.first()?.path.clone(),
                files: e.files.len(),
                added: e.added(),
                removed: e.removed(),
            })
        });
        let at = |key: &str| call[key].as_str().and_then(millis);
        Some(Self {
            id: call["toolUseId"].as_str().unwrap_or_default().to_owned(),
            tool: tool.to_owned(),
            outcome: match call["status"].as_str() {
                Some("completed") => Outcome::Done,
                Some("failed") => Outcome::Failed,
                _ => Outcome::Running,
            },
            started: at("startedAt"),
            ended: at("completedAt"),
            summary: clip(&summary, MAX_TEXT),
            target: clip(&target(tool, input), MAX_TEXT),
            change,
        })
    }

    pub fn list(json: &str) -> Vec<Arc<Self>> {
        let calls: Vec<Value> = serde_json::from_str(json).unwrap_or_default();
        calls.iter().filter_map(Self::read).map(Arc::new).collect()
    }

    /// `Tool · target` (`agentActionText`).
    pub fn action(&self, root: Option<&str>) -> String {
        match clip(&relativize(&self.target, root), 64) {
            t if t.is_empty() => self.tool.clone(),
            t => format!("{} · {t}", self.tool),
        }
    }
}

/// Paths under the worktree read relative to it, wherever they are.
pub fn relativize(text: &str, root: Option<&str>) -> String {
    match root.map(|r| r.trim_end_matches(['/', '\\'])) {
        Some(root) if !root.is_empty() => text
            .replace(&format!("{root}/"), "")
            .replace(&format!("{root}\\"), ""),
        _ => text.to_owned(),
    }
}

/// First line of a result without its Markdown marks.
pub fn result_line(text: &str) -> String {
    let line = first_line(text);
    let heading = line.trim_start_matches('#');
    let line = if heading.len() < line.len() && heading.starts_with(' ') {
        heading.trim_start()
    } else {
        line
    };
    let bullet = line.strip_prefix("- ").or_else(|| line.strip_prefix("* "));
    let line = bullet.unwrap_or(line).trim_start();
    clip(
        &line.replace("**", "").replace("__", "").replace('`', ""),
        140,
    )
}

/// Calls per time bin over `start..end`, oldest first.
pub fn sparkline(steps: &[Arc<Step>], start: i64, end: i64) -> [u16; BINS] {
    let mut bins = [0; BINS];
    let span = (end - start).max(1);
    for at in steps.iter().filter_map(|s| s.started) {
        let i = (at - start).max(0) * BINS as i64 / span;
        bins[(i as usize).min(BINS - 1)] += 1;
    }
    bins
}

/// `formatAge`: seconds stay exact up to two minutes.
pub fn age(secs: u64) -> String {
    match secs {
        0..120 => format!("{secs}s"),
        120..3_600 => format!("{}m", secs / 60),
        3_600..172_800 => format!("{}h {}m", secs / 3600, secs / 60 % 60),
        _ => format!("{}d", secs / 86_400),
    }
}

/// `agentRecency`: how long ago in words, and whether a running agent has
/// gone quiet. `bare` leaves out "ago".
pub fn recency(ms: i64, running: bool, bare: bool) -> (String, bool) {
    use crate::i18n::{t, tf};
    let ms = ms.max(0) as u64;
    let secs = ms / 1000;
    if running && ms > 60_000 {
        return (tf("chat", "agent_quiet", &[("age", &age(secs))]), true);
    }
    let text = match ms {
        0..2_000 => t("chat", "agent_time_now").to_owned(),
        _ if bare => age(secs),
        _ => tf("chat", "agent_time_ago", &[("age", &age(secs))]),
    };
    (text, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn step(tool: &str, input: Value) -> Step {
        Step::read(&json!({"toolName": tool, "input": input, "status": "running"})).unwrap()
    }

    #[test]
    fn an_action_names_its_target_relative_to_the_worktree() {
        let root = Some("/w/tree/");
        let of = |tool, input| step(tool, input).action(root);
        assert_eq!(
            of(
                "Read",
                json!({"file_path": "/w/tree/src/a.rs", "offset": 9})
            ),
            "Read · src/a.rs:9"
        );
        assert_eq!(
            of("Grep", json!({"pattern": "x y", "path": "/w/tree/src"})),
            "Grep · \"x y\" src"
        );
        assert_eq!(
            of("Bash", json!({"command": "\n ls -l \npwd"})),
            "Bash · ls -l"
        );
        assert_eq!(of("Mystery", json!({})), "Mystery");
        let long = of("Bash", json!({"command": "x".repeat(90)}));
        assert_eq!(long.chars().count(), "Bash · ".chars().count() + 64);
        assert!(long.ends_with('…'));
    }

    #[test]
    fn a_step_keeps_counts_not_contents() {
        let body = "line\n".repeat(5000);
        let s = step("Write", json!({"file_path": "a.rs", "content": body}));
        let change = s.change.clone().unwrap();
        assert_eq!((change.added, change.removed, change.files), (5000, 0, 1));
        assert!(format!("{s:?}").len() < 500);
        let failed = json!({"toolName": "Odd", "status": "failed", "error": "No luck"});
        let failed = Step::read(&failed).unwrap();
        assert_eq!(
            (failed.outcome, failed.summary.as_str()),
            (Outcome::Failed, "No luck")
        );
        let huge = json!({"toolName": "Odd", "response": {"text": body}});
        assert_eq!(Step::read(&huge).unwrap().summary.chars().count(), MAX_TEXT);
    }

    #[test]
    fn calls_fall_into_time_bins() {
        let at = |ms: i64| {
            let mut s = step("Read", json!({}));
            s.started = Some(ms);
            Arc::new(s)
        };
        let steps = [at(0), at(10), at(799), at(900), at(-5)];
        assert_eq!(sparkline(&steps, 0, 800), [3, 0, 0, 0, 0, 0, 0, 2]);
    }

    #[test]
    fn results_and_ages_read_like_the_reference() {
        assert_eq!(result_line("\n## **Done** `x`\nmore"), "Done x");
        assert_eq!(result_line("- item"), "item");
        assert_eq!(result_line("#hash"), "#hash");
        assert_eq!(age(74), "74s");
        assert_eq!(age(180), "3m");
        assert_eq!(age(3_900), "1h 5m");
        assert_eq!(age(3 * 86_400), "3d");
        assert_eq!(recency(0, true, false).0, "now");
        assert_eq!(recency(4_000, true, false).0, "4s ago");
        assert_eq!(recency(4_000, false, true).0, "4s");
        assert_eq!(recency(90_000, true, false), ("quiet 90s".into(), true));
        assert!(!recency(90_000, false, false).1);
    }
}
