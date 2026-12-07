//! Progress summaries derived from a wrapped agent CLI's JSON-lines output.
//!
//! When the command prints Claude Code `--output-format stream-json`,
//! Codex `exec --json`, or Antigravity `--output-format stream-json`/`json`
//! events on stdout, the launcher turns them into a short line for the run
//! ("12 tool calls · editing src/foo.rs", then the first line of the final
//! answer) and sends it as `child_run.update`.
//!
//! This module is pure: it sees a copy of stdout *after* the bytes were
//! written through, keeps no more than one capped partial line, and never
//! reports a failure. Anything it does not recognise (plain text, other
//! JSON) produces no summary at all, so a script that reports its own
//! progress with `claudette agent report` is never overwritten.
//!
//! What a summary may contain is deliberately narrow: counts, a tool name,
//! a file path, a program's base name (never its arguments, which can hold
//! credentials) and the first line of the agent's final message or error.

use std::collections::HashSet;
use std::path::Path;
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde::de::IgnoredAny;

/// Longest line the summarizer parses. Longer lines (a Claude `Write` of a
/// big file, a huge tool result) are skipped; their bytes still pass
/// through untouched.
pub const MAX_LINE_BYTES: usize = 4 * 1024 * 1024;
/// Least time between two `child_run.update` calls while the run is going.
pub const MIN_UPDATE_INTERVAL: Duration = Duration::from_secs(5);
/// Most distinct tool-call ids remembered for de-duplication.
const MAX_TRACKED_IDS: usize = 100_000;
/// Splits a byte stream into lines across chunk boundaries. A line longer
/// than [`MAX_LINE_BYTES`] is dropped whole and the splitter resumes at the
/// next newline.
#[derive(Default)]
pub struct LineSplitter {
    buf: Vec<u8>,
    overflowed: bool,
}

impl LineSplitter {
    pub fn push(&mut self, mut chunk: &[u8], mut on_line: impl FnMut(&[u8])) {
        while let Some(pos) = chunk.iter().position(|&b| b == b'\n') {
            let (head, rest) = chunk.split_at(pos);
            if !self.overflowed && self.buf.len() + head.len() <= MAX_LINE_BYTES {
                if self.buf.is_empty() {
                    on_line(head);
                } else {
                    self.buf.extend_from_slice(head);
                    on_line(&self.buf);
                }
            }
            self.buf.clear();
            self.overflowed = false;
            chunk = &rest[1..];
        }
        if self.overflowed {
            return;
        }
        if self.buf.len() + chunk.len() > MAX_LINE_BYTES {
            self.buf.clear();
            self.overflowed = true;
        } else {
            self.buf.extend_from_slice(chunk);
        }
    }

    /// The last line, when the stream ended without a newline.
    pub fn finish(&mut self, mut on_line: impl FnMut(&[u8])) {
        if !self.overflowed && !self.buf.is_empty() {
            on_line(&self.buf);
        }
        self.buf.clear();
        self.overflowed = false;
    }
}

/// Which agent format the output turned out to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    Claude,
    Codex,
    Antigravity,
}

/// Running state of one run's summary.
pub struct Summarizer {
    cwd: Option<std::path::PathBuf>,
    splitter: LineSplitter,
    format: Option<Format>,
    tool_ids: HashSet<String>,
    tool_calls: usize,
    activity: Option<String>,
    /// Codex: the latest agent message, which becomes the final answer when
    /// the turn completes.
    last_message: Option<String>,
    outcome: Option<String>,
}

impl Summarizer {
    /// `cwd` shortens absolute paths under it to relative ones.
    pub fn new(cwd: Option<std::path::PathBuf>) -> Self {
        Self {
            cwd,
            splitter: LineSplitter::default(),
            format: None,
            tool_ids: HashSet::new(),
            tool_calls: 0,
            activity: None,
            last_message: None,
            outcome: None,
        }
    }

    /// Feed the next chunk of stdout.
    pub fn push(&mut self, chunk: &[u8]) {
        let mut splitter = std::mem::take(&mut self.splitter);
        splitter.push(chunk, |line| self.line(line));
        self.splitter = splitter;
    }

    /// The stream ended.
    pub fn finish(&mut self) {
        let mut splitter = std::mem::take(&mut self.splitter);
        splitter.finish(|line| self.line(line));
        self.splitter = splitter;
    }

    /// The summary to show now, or `None` when the output is not a known
    /// agent format or there is nothing to say yet.
    pub fn summary(&self) -> Option<String> {
        self.format?;
        if let Some(outcome) = &self.outcome {
            return Some(outcome.clone());
        }
        let calls = match self.tool_calls {
            0 => None,
            1 => Some("1 tool call".to_string()),
            n => Some(format!("{n} tool calls")),
        };
        match (calls, &self.activity) {
            (Some(c), Some(a)) => Some(format!("{c} · {a}")),
            (Some(c), None) => Some(c),
            (None, Some(a)) => Some(a.clone()),
            (None, None) => None,
        }
    }

    fn line(&mut self, line: &[u8]) {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let start = line.iter().position(|b| !b.is_ascii_whitespace());
        if start.map(|i| line[i]) != Some(b'{') {
            return;
        }
        // One format per run: once known, the other parsers are skipped.
        if matches!(self.format, None | Some(Format::Claude))
            && let Ok(event) = serde_json::from_slice::<ClaudeEvent>(line)
            && self.claude(event)
        {
            self.format = Some(Format::Claude);
            return;
        }
        if matches!(self.format, None | Some(Format::Codex))
            && let Ok(event) = serde_json::from_slice::<CodexEvent>(line)
            && self.codex(event)
        {
            self.format = Some(Format::Codex);
            return;
        }
        if matches!(self.format, None | Some(Format::Antigravity)) {
            if let Ok(event) = serde_json::from_slice::<AntigravityEvent>(line)
                && self.antigravity(event)
            {
                self.format = Some(Format::Antigravity);
                return;
            }
            if self.format.is_none()
                && let Ok(envelope) = serde_json::from_slice::<AntigravityJsonEnvelope>(line)
                && self.antigravity_json(envelope)
            {
                self.format = Some(Format::Antigravity);
            }
        }
    }

    /// A new tool call, counted once per id.
    fn tool_call(&mut self, id: Option<&str>, activity: String) {
        let new = match id {
            Some(id) if !id.is_empty() => {
                if self.tool_ids.contains(id) {
                    false
                } else {
                    if self.tool_ids.len() < MAX_TRACKED_IDS {
                        self.tool_ids.insert(id.to_string());
                    }
                    true
                }
            }
            _ => true,
        };
        if new {
            self.tool_calls += 1;
            self.activity = Some(activity);
            // Work after a result (a further turn): show progress again.
            self.outcome = None;
        }
    }

    /// Returns whether `event` is a Claude stream-json event.
    fn claude(&mut self, event: ClaudeEvent) -> bool {
        match event.kind.as_str() {
            "system" => event.subtype.is_some() && event.session_id.is_some(),
            "user" => event.message.is_some() && event.session_id.is_some(),
            "assistant" => {
                let Some(message) = event.message else {
                    return false;
                };
                if event.session_id.is_none() {
                    return false;
                }
                for block in message.content {
                    if block.kind == "tool_use" {
                        let name = block.name.unwrap_or_default();
                        let activity = claude_activity(&name, &block.input, self.cwd.as_deref());
                        self.tool_call(block.id.as_deref(), activity);
                    }
                }
                true
            }
            "result" => {
                if event.session_id.is_none() || event.subtype.is_none() {
                    return false;
                }
                let text = event.result.as_deref().and_then(first_line);
                self.outcome = Some(if event.is_error.unwrap_or(false) {
                    match text {
                        Some(t) => format!("error: {t}"),
                        None => format!("error: {}", event.subtype.as_deref().unwrap_or("")),
                    }
                } else {
                    text.unwrap_or_else(|| "done".to_string())
                });
                true
            }
            _ => false,
        }
    }

    /// Returns whether `event` shows the output is Codex `exec --json`.
    /// Only Codex-specific shapes (`thread.started` with a thread id, an
    /// `item.*` event with a known item type) say so; the generic-looking
    /// `turn.*` and `error` events count only once the format is known, so
    /// an unrelated JSON log line such as `{"type":"error",...}` never
    /// produces a summary.
    fn codex(&mut self, event: CodexEvent) -> bool {
        let known = self.format == Some(Format::Codex);
        match event.kind.as_str() {
            "thread.started" => event.thread_id.is_some(),
            "item.started" | "item.updated" | "item.completed" => {
                let Some(item) = event.item else {
                    return false;
                };
                if item.id.is_none() {
                    return false;
                }
                let completed = event.kind == "item.completed";
                match item.kind.as_str() {
                    "command_execution" => {
                        let program = item
                            .command
                            .as_deref()
                            .and_then(command_program)
                            .unwrap_or_else(|| "a command".to_string());
                        self.tool_call(item.id.as_deref(), format!("running {program}"));
                    }
                    "file_change" => {
                        let paths: Vec<&str> = item
                            .changes
                            .iter()
                            .filter_map(|c| c.path.as_deref())
                            .collect();
                        let activity = match paths.split_first() {
                            None => "editing files".to_string(),
                            Some((first, rest)) => {
                                let first = display_path(first, self.cwd.as_deref());
                                if rest.is_empty() {
                                    format!("editing {first}")
                                } else {
                                    format!("editing {first} and {} more", rest.len())
                                }
                            }
                        };
                        self.tool_call(item.id.as_deref(), activity);
                    }
                    "mcp_tool_call" => {
                        let server = item.server.as_deref().map(clean).unwrap_or_default();
                        let tool = item.tool.as_deref().map(clean).unwrap_or_default();
                        self.tool_call(item.id.as_deref(), format!("using {server}.{tool}"));
                    }
                    "web_search" => {
                        self.tool_call(item.id.as_deref(), "searching the web".to_string());
                    }
                    "collab_tool_call" => {
                        self.tool_call(item.id.as_deref(), "working with another agent".into());
                    }
                    "agent_message" if completed => {
                        if let Some(text) = item.text.as_deref().and_then(first_line) {
                            self.last_message = Some(text);
                        }
                    }
                    "agent_message" | "reasoning" | "todo_list" | "error" => {}
                    _ => return false,
                }
                true
            }
            "turn.started" if known => {
                // A new turn: the previous answer no longer describes it.
                self.outcome = None;
                self.last_message = None;
                false
            }
            "turn.completed" if known => {
                self.outcome = Some(
                    self.last_message
                        .clone()
                        .unwrap_or_else(|| "done".to_string()),
                );
                false
            }
            "turn.failed" | "error" if known => {
                let message = event
                    .error
                    .and_then(|e| e.message)
                    .or(event.message)
                    .as_deref()
                    .and_then(first_line);
                if let Some(message) = message {
                    self.outcome = Some(format!("error: {message}"));
                }
                false
            }
            _ => false,
        }
    }

    /// Returns whether `event` is an Antigravity `--output-format stream-json`
    /// event. Each tool step emits both `ACTIVE` and `DONE` with the same
    /// `step_index`, so tool calls are deduplicated by `step_index`.
    fn antigravity(&mut self, event: AntigravityEvent) -> bool {
        let known = self.format == Some(Format::Antigravity);
        match event.event.as_str() {
            "init" => event.conversation_id.is_some() && event.init.is_some(),
            "step_update" => {
                let Some(step) = event.step_update else {
                    return false;
                };
                let (Some(idx), Some(step_type)) = (step.step_index, step.step_type.as_deref())
                else {
                    return false;
                };
                match step_type {
                    "user_input" => {
                        // Multi-turn `--input-format stream-json`: clear any
                        // previous turn's final answer.
                        self.outcome = None;
                        true
                    }
                    "tool" => {
                        let has_subagent = step.subagent_info.is_some();
                        let (name, params) = match step.tool_info {
                            Some(info) => (
                                step.tool_name
                                    .as_deref()
                                    .or(info.name.as_deref())
                                    .unwrap_or_default()
                                    .to_string(),
                                info.parameters,
                            ),
                            None => (step.tool_name.unwrap_or_default(), Default::default()),
                        };
                        let activity =
                            antigravity_activity(&name, &params, has_subagent, self.cwd.as_deref());
                        let id = format!("agy-step-{idx}");
                        self.tool_call(Some(&id), activity);
                        true
                    }
                    "agent_response" | "checkpoint" => true,
                    _ => false,
                }
            }
            "result" => {
                let Some(result) = event.result else {
                    return false;
                };
                let Some(status) = result.status.as_deref() else {
                    return false;
                };
                if result.conversation_id.is_none() || (!known && result.num_turns.is_none()) {
                    return false;
                }
                self.outcome = Some(antigravity_outcome(
                    status,
                    result.response.as_deref(),
                    result.error.as_deref(),
                ));
                true
            }
            _ => false,
        }
    }

    /// Returns whether `envelope` is a single-line Antigravity
    /// `--output-format json` result envelope.
    fn antigravity_json(&mut self, envelope: AntigravityJsonEnvelope) -> bool {
        if !matches!(
            envelope.status.as_str(),
            "SUCCESS" | "ERROR" | "CANCELED" | "INTERRUPTED" | "INVALID" | "WAITING" | "RUNNING"
        ) {
            return false;
        }
        self.outcome = Some(antigravity_outcome(
            &envelope.status,
            envelope.response.as_deref(),
            envelope.error.as_deref(),
        ));
        true
    }
}

/// When the next update may go out: at most one per
/// [`MIN_UPDATE_INTERVAL`], and only when the summary changed.
#[derive(Default)]
pub struct Throttle {
    last_at: Option<Instant>,
    last_sent: Option<String>,
}

impl Throttle {
    /// The summary to send at `now`, if any. Marks it sent.
    pub fn take(&mut self, now: Instant, current: Option<String>) -> Option<String> {
        let current = current?;
        if self.last_sent.as_deref() == Some(current.as_str()) {
            return None;
        }
        if let Some(at) = self.last_at
            && now.saturating_duration_since(at) < MIN_UPDATE_INTERVAL
        {
            return None;
        }
        self.last_at = Some(now);
        self.last_sent = Some(current.clone());
        Some(current)
    }

    /// The summary still unsent when the run ends, regardless of the
    /// interval: the final answer usually arrives just before the command
    /// exits, and the GUI ignores updates once the run is finished.
    pub fn take_final(&mut self, current: Option<String>) -> Option<String> {
        let current = current?;
        if self.last_sent.as_deref() == Some(current.as_str()) {
            return None;
        }
        self.last_sent = Some(current.clone());
        Some(current)
    }
}

// --------------------------------------------------------------- events

#[derive(Deserialize)]
struct ClaudeEvent {
    #[serde(rename = "type")]
    kind: String,
    subtype: Option<String>,
    session_id: Option<IgnoredAny>,
    message: Option<ClaudeMessage>,
    result: Option<String>,
    is_error: Option<bool>,
}

#[derive(Deserialize)]
struct ClaudeMessage {
    #[serde(default)]
    content: ClaudeContent,
}

/// `content` is a list of blocks, or a plain string in user messages.
#[derive(Default)]
struct ClaudeContent(Vec<ClaudeBlock>);

impl IntoIterator for ClaudeContent {
    type Item = ClaudeBlock;
    type IntoIter = std::vec::IntoIter<ClaudeBlock>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl<'de> Deserialize<'de> for ClaudeContent {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Blocks(Vec<ClaudeBlock>),
            Other(IgnoredAny),
        }
        Ok(match Raw::deserialize(d)? {
            Raw::Blocks(blocks) => Self(blocks),
            Raw::Other(_) => Self(Vec::new()),
        })
    }
}

#[derive(Deserialize)]
struct ClaudeBlock {
    #[serde(rename = "type")]
    kind: String,
    id: Option<String>,
    name: Option<String>,
    #[serde(default)]
    input: ToolInput,
}

/// The few tool-input fields a summary uses; everything else (file
/// contents, patches, prompts) is skipped without being kept.
#[derive(Deserialize, Default)]
struct ToolInput {
    #[serde(default, deserialize_with = "lenient_string")]
    file_path: Option<String>,
    #[serde(default, deserialize_with = "lenient_string")]
    notebook_path: Option<String>,
    #[serde(default, deserialize_with = "lenient_string")]
    path: Option<String>,
    #[serde(default, deserialize_with = "lenient_string")]
    command: Option<String>,
}

/// A string, or `None` for any other JSON value: tools (MCP ones above
/// all) use these field names for arrays and objects too, and one odd
/// field must not hide the whole tool call.
fn lenient_string<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Raw {
        Str(String),
        Other(IgnoredAny),
    }
    Ok(match Raw::deserialize(d)? {
        Raw::Str(s) => Some(s),
        Raw::Other(_) => None,
    })
}

#[derive(Deserialize)]
struct CodexEvent {
    #[serde(rename = "type")]
    kind: String,
    thread_id: Option<IgnoredAny>,
    item: Option<CodexItem>,
    error: Option<CodexError>,
    message: Option<String>,
}

#[derive(Deserialize)]
struct CodexItem {
    #[serde(rename = "type")]
    kind: String,
    id: Option<String>,
    command: Option<String>,
    #[serde(default)]
    changes: Vec<CodexChange>,
    server: Option<String>,
    tool: Option<String>,
    text: Option<String>,
}

#[derive(Deserialize)]
struct CodexChange {
    path: Option<String>,
}

#[derive(Deserialize)]
struct CodexError {
    message: Option<String>,
}

#[derive(Deserialize)]
struct AntigravityEvent {
    event: String,
    conversation_id: Option<IgnoredAny>,
    init: Option<AntigravityInit>,
    step_update: Option<AntigravityStepUpdate>,
    result: Option<AntigravityResult>,
}

#[derive(Deserialize)]
struct AntigravityInit {
    #[serde(default)]
    #[allow(dead_code)]
    tools: Option<IgnoredAny>,
}

#[derive(Deserialize)]
struct AntigravityStepUpdate {
    step_index: Option<u64>,
    step_type: Option<String>,
    tool_name: Option<String>,
    tool_info: Option<AntigravityToolInfo>,
    subagent_info: Option<IgnoredAny>,
}

#[derive(Deserialize)]
struct AntigravityToolInfo {
    name: Option<String>,
    #[serde(default)]
    parameters: AntigravityToolParams,
}

#[derive(Deserialize, Default)]
struct AntigravityToolParams {
    #[serde(rename = "CommandLine", default, deserialize_with = "lenient_string")]
    command_line: Option<String>,
    #[serde(default, deserialize_with = "lenient_string")]
    command: Option<String>,
    #[serde(rename = "TargetFile", default, deserialize_with = "lenient_string")]
    target_file: Option<String>,
    #[serde(rename = "Path", default, deserialize_with = "lenient_string")]
    path: Option<String>,
    #[serde(rename = "AbsolutePath", default, deserialize_with = "lenient_string")]
    absolute_path: Option<String>,
    #[serde(default, deserialize_with = "lenient_string")]
    file_path: Option<String>,
    #[serde(rename = "path", default, deserialize_with = "lenient_string")]
    path_lower: Option<String>,
    #[serde(rename = "SearchPath", default, deserialize_with = "lenient_string")]
    search_path: Option<String>,
    #[serde(
        rename = "SearchDirectory",
        default,
        deserialize_with = "lenient_string"
    )]
    search_directory: Option<String>,
    #[serde(rename = "DirectoryPath", default, deserialize_with = "lenient_string")]
    directory_path: Option<String>,
    #[serde(rename = "ServerName", default, deserialize_with = "lenient_string")]
    server_name: Option<String>,
    #[serde(rename = "ToolName", default, deserialize_with = "lenient_string")]
    tool_name: Option<String>,
}

#[derive(Deserialize)]
struct AntigravityResult {
    conversation_id: Option<IgnoredAny>,
    status: Option<String>,
    response: Option<String>,
    error: Option<String>,
    num_turns: Option<IgnoredAny>,
}

#[derive(Deserialize)]
struct AntigravityJsonEnvelope {
    #[allow(dead_code)]
    conversation_id: String,
    status: String,
    response: Option<String>,
    error: Option<String>,
    #[allow(dead_code)]
    duration_seconds: f64,
    #[allow(dead_code)]
    num_turns: u64,
    #[allow(dead_code)]
    usage: IgnoredAny,
}

// -------------------------------------------------------------- helpers

fn claude_activity(name: &str, input: &ToolInput, cwd: Option<&Path>) -> String {
    let path = || {
        input
            .file_path
            .as_deref()
            .or(input.notebook_path.as_deref())
            .map(|p| display_path(p, cwd))
    };
    match name {
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => match path() {
            Some(p) => format!("editing {p}"),
            None => "editing files".to_string(),
        },
        "Read" => match path() {
            Some(p) => format!("reading {p}"),
            None => "reading files".to_string(),
        },
        "Bash" => {
            let program = input
                .command
                .as_deref()
                .and_then(command_program)
                .unwrap_or_else(|| "a command".to_string());
            format!("running {program}")
        }
        "Grep" | "Glob" | "LS" => match input.path.as_deref() {
            Some(p) => format!("searching {}", display_path(p, cwd)),
            None => "searching".to_string(),
        },
        "WebFetch" | "WebSearch" => "browsing the web".to_string(),
        "Task" | "Agent" => "running a subagent".to_string(),
        "TodoWrite" => "updating the todo list".to_string(),
        "" => "using a tool".to_string(),
        other => format!("using {}", clean(other)),
    }
}

fn antigravity_outcome(status: &str, response: Option<&str>, error: Option<&str>) -> String {
    if status == "SUCCESS" {
        response
            .and_then(first_line)
            .unwrap_or_else(|| "done".to_string())
    } else {
        match error.and_then(first_line) {
            Some(t) => format!("error: {t}"),
            None => format!("error: {}", clean(status)),
        }
    }
}

fn antigravity_activity(
    name: &str,
    params: &AntigravityToolParams,
    has_subagent: bool,
    cwd: Option<&Path>,
) -> String {
    if has_subagent {
        return "running a subagent".to_string();
    }
    let file_path = || {
        params
            .target_file
            .as_deref()
            .or(params.path.as_deref())
            .or(params.absolute_path.as_deref())
            .or(params.file_path.as_deref())
            .or(params.path_lower.as_deref())
            .map(|p| display_path(p, cwd))
    };
    let search_path = || {
        params
            .search_path
            .as_deref()
            .or(params.search_directory.as_deref())
            .or(params.directory_path.as_deref())
            .or(params.path.as_deref())
            .or(params.path_lower.as_deref())
            .map(|p| display_path(p, cwd))
    };
    match name {
        "write_to_file"
        | "write_file"
        | "edit_file"
        | "replace_file_content"
        | "multi_replace_file_content"
        | "sed_file"
        | "notebook_edit" => match file_path() {
            Some(p) => format!("editing {p}"),
            None => "editing files".to_string(),
        },
        "read_file" | "view_file" | "view_file_outline" | "view_code_item" => match file_path() {
            Some(p) => format!("reading {p}"),
            None => "reading files".to_string(),
        },
        "run_command" => {
            let program = params
                .command_line
                .as_deref()
                .or(params.command.as_deref())
                .and_then(command_program)
                .unwrap_or_else(|| "a command".to_string());
            format!("running {program}")
        }
        "grep_search" | "find_by_name" | "list_dir" => match search_path() {
            Some(p) => format!("searching {p}"),
            None => "searching".to_string(),
        },
        "search_web" | "read_url_content" | "browser_subagent" | "open_browser_url" => {
            "browsing the web".to_string()
        }
        "invoke_subagent" | "run_workflow" => "running a subagent".to_string(),
        "update_steps" => "updating the task list".to_string(),
        "call_mcp_tool" => match (
            params
                .server_name
                .as_deref()
                .map(clean)
                .filter(|s| !s.is_empty()),
            params
                .tool_name
                .as_deref()
                .map(clean)
                .filter(|s| !s.is_empty()),
        ) {
            (Some(s), Some(t)) => format!("using {s}.{t}"),
            (_, Some(t)) => format!("using {t}"),
            _ => "using an MCP tool".to_string(),
        },
        "" => "using a tool".to_string(),
        other => format!("using {}", clean(other)),
    }
}

/// The base name of the program a shell command line runs, unwrapping a
/// `sh -c` / `bash -lc` wrapper and skipping `VAR=value` assignments. Only
/// the name is kept: arguments can hold credentials.
pub fn command_program(command: &str) -> Option<String> {
    let mut tokens = command
        .split_whitespace()
        .map(|t| t.trim_matches(['\'', '"']));
    let mut first = tokens.find(|t| !t.is_empty() && !t.contains('='))?;
    let base = |t: &str| {
        t.rsplit(['/', '\\'])
            .next()
            .unwrap_or(t)
            .trim_end_matches(".exe")
            .to_string()
    };
    if matches!(
        base(first).as_str(),
        "sh" | "bash" | "zsh" | "dash" | "fish"
    ) && let Some(flag) = tokens.next()
        && flag.starts_with('-')
        && flag.ends_with('c')
        && let Some(inner) = tokens.find(|t| !t.is_empty() && !t.contains('='))
    {
        first = inner;
    }
    let name = clean(&base(first));
    (!name.is_empty()).then_some(name)
}

/// `path` relative to `cwd` when it is under it, cleaned for one line.
pub fn display_path(path: &str, cwd: Option<&Path>) -> String {
    let p = Path::new(path);
    let shown = cwd
        .and_then(|cwd| p.strip_prefix(cwd).ok())
        .filter(|rel| !rel.as_os_str().is_empty())
        .map(|rel| rel.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string());
    clean(&shown)
}

/// The first non-blank line of `text`, cleaned.
fn first_line(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(clean)
        .filter(|l| !l.is_empty())
}

/// Control characters become spaces. No length cap here: the summary is
/// redacted and then truncated as a whole when it is sent
/// (`text::scrub_and_truncate`). Cutting first could leave a prefix of the
/// credential that the exact-match redaction no longer recognises.
fn clean(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLAUDE: &str = include_str!("fixtures/claude-stream.jsonl");
    const CODEX: &str = include_str!("fixtures/codex-exec.jsonl");
    const CODEX_FAILED: &str = include_str!("fixtures/codex-exec-failed.jsonl");
    const AGY: &str = include_str!("fixtures/agy-stream.jsonl");

    fn summarizer() -> Summarizer {
        Summarizer::new(Some("/work/repo".into()))
    }

    /// Feed `text` in chunks of `size` bytes, recording the summary after
    /// every line.
    fn feed(s: &mut Summarizer, text: &[u8], size: usize) -> Vec<Option<String>> {
        let mut seen = Vec::new();
        for chunk in text.chunks(size) {
            s.push(chunk);
            seen.push(s.summary());
        }
        s.finish();
        seen.push(s.summary());
        seen
    }

    #[test]
    fn claude_stream_json_counts_tool_calls_and_ends_with_the_result() {
        let mut s = summarizer();
        let lines: Vec<&str> = CLAUDE.lines().collect();
        let mut after = Vec::new();
        for line in &lines {
            s.push(line.as_bytes());
            s.push(b"\n");
            after.push(s.summary());
        }
        // System events: recognised, nothing to say yet.
        assert_eq!(after[0], None);
        assert_eq!(
            after[4].as_deref(),
            Some("1 tool call · reading src/main.rs")
        );
        // Only the program name of a Bash command: never its arguments or
        // the assignment before it.
        assert_eq!(after[7].as_deref(), Some("2 tool calls · running cargo"));
        assert_eq!(
            after[9].as_deref(),
            Some("3 tool calls · editing src/foo.rs")
        );
        // The same tool_use re-emitted under one message id counts once.
        assert_eq!(
            after[10].as_deref(),
            Some("3 tool calls · editing src/foo.rs")
        );
        // The first non-blank line of the final result.
        assert_eq!(
            after.last().unwrap().as_deref(),
            Some("Fixed the off-by-one in foo.rs.")
        );
        for summary in after.iter().flatten() {
            assert!(!summary.contains("ghp_secret"), "{summary}");
            assert!(!summary.contains("GITHUB_TOKEN"), "{summary}");
        }
    }

    #[test]
    fn codex_exec_json_counts_items_once_and_ends_with_the_last_message() {
        let mut s = summarizer();
        let mut after = Vec::new();
        for line in CODEX.lines() {
            s.push(format!("{line}\n").as_bytes());
            after.push(s.summary());
        }
        assert_eq!(after[0], None);
        assert_eq!(after[3].as_deref(), Some("1 tool call · running ls"));
        // item.completed for the same item id does not count again.
        assert_eq!(after[4].as_deref(), Some("1 tool call · running ls"));
        assert_eq!(
            after[6].as_deref(),
            Some("2 tool calls · editing src/foo.rs and 1 more")
        );
        assert_eq!(
            after[7].as_deref(),
            Some("3 tool calls · using github.get_issue")
        );
        assert_eq!(after.last().unwrap().as_deref(), Some("ok"));
        for summary in after.iter().flatten() {
            assert!(!summary.contains("sk-secret"), "{summary}");
            assert!(!summary.contains("/tmp"), "{summary}");
        }
    }

    #[test]
    fn codex_turn_failed_reports_the_error() {
        let mut s = summarizer();
        feed(&mut s, CODEX_FAILED.as_bytes(), 4096);
        assert_eq!(
            s.summary().as_deref(),
            Some("error: stream disconnected before completion")
        );
    }

    #[test]
    fn claude_error_result_is_prefixed() {
        let mut s = summarizer();
        s.push(
            br#"{"type":"result","subtype":"error_max_turns","is_error":true,"session_id":"s"}"#,
        );
        s.finish();
        assert_eq!(s.summary().as_deref(), Some("error: error_max_turns"));
    }

    #[test]
    fn agy_stream_json_counts_steps_once_and_ends_with_the_result() {
        let mut s = summarizer();
        let mut after = Vec::new();
        for line in AGY.lines() {
            s.push(line.as_bytes());
            s.push(b"\n");
            after.push(s.summary());
        }
        // init + user_input + agent_response: recognised, nothing to say yet.
        assert_eq!(after[0], None);
        assert_eq!(
            after[3].as_deref(),
            Some("1 tool call · reading src/main.rs")
        );
        // DONE for the same step_index does not double-count.
        assert_eq!(
            after[4].as_deref(),
            Some("1 tool call · reading src/main.rs")
        );
        assert_eq!(after[5].as_deref(), Some("2 tool calls · running cargo"));
        assert_eq!(after[6].as_deref(), Some("2 tool calls · running cargo"));
        assert_eq!(
            after[7].as_deref(),
            Some("3 tool calls · editing src/foo.rs")
        );
        assert_eq!(
            after.last().unwrap().as_deref(),
            Some("Fixed the bug in foo.rs.")
        );
        for summary in after.iter().flatten() {
            assert!(!summary.contains("ghp_secret"), "{summary}");
            assert!(!summary.contains("GITHUB_TOKEN"), "{summary}");
        }
    }

    #[test]
    fn agy_error_and_single_json_envelope_and_multi_turn_are_handled() {
        // Error result in stream-json (e.g. invalid model, no prior init).
        let mut s = summarizer();
        s.push(
            br#"{"event":"result","result":{"conversation_id":"","status":"ERROR","response":"","error":"invalid model selection\nAvailable models:","duration_seconds":0,"num_turns":0,"usage":{"total_tokens":0}}}"#,
        );
        s.finish();
        assert_eq!(
            s.summary().as_deref(),
            Some("error: invalid model selection")
        );

        // Single-line `--output-format json` envelope.
        let mut s = summarizer();
        s.push(
            br#"{"conversation_id":"c1","status":"SUCCESS","response":"All good.\nDetails","duration_seconds":1.2,"num_turns":1,"usage":{"total_tokens":50}}"#,
        );
        s.finish();
        assert_eq!(s.summary().as_deref(), Some("All good."));

        // Multi-turn `--input-format stream-json`: a new user_input clears the previous outcome.
        let mut s = summarizer();
        s.push(AGY.as_bytes());
        assert_eq!(s.summary().as_deref(), Some("Fixed the bug in foo.rs."));
        s.push(
            br#"{"event":"step_update","step_update":{"conversation_id":"c1","step_index":6,"state":"DONE","step_type":"user_input"}}
"#,
        );
        assert_eq!(
            s.summary().as_deref(),
            Some("3 tool calls · editing src/foo.rs")
        );
    }

    #[test]
    fn summaries_do_not_depend_on_chunk_boundaries_or_line_endings() {
        let crlf = CLAUDE.replace('\n', "\r\n");
        for text in [CLAUDE.to_string(), crlf] {
            let want = {
                let mut s = summarizer();
                s.push(text.as_bytes());
                s.finish();
                s.summary()
            };
            for size in [1, 7, 64, 1000] {
                let mut s = summarizer();
                feed(&mut s, text.as_bytes(), size);
                assert_eq!(s.summary(), want, "chunk size {size}");
            }
        }
        // A last line without a newline is still read.
        let mut s = summarizer();
        s.push(CODEX.trim_end().as_bytes());
        assert_eq!(
            s.summary().as_deref(),
            Some("3 tool calls · using github.get_issue")
        );
        s.finish();
        assert_eq!(s.summary().as_deref(), Some("ok"));
    }

    #[test]
    fn plain_text_and_unknown_json_give_no_summary() {
        let inputs: [&[u8]; 9] = [
            b"{\"type\":\"error\",\"message\":\"boom\"}\n",
            b"{\"type\":\"turn.completed\"}\n{\"type\":\"turn.failed\",\"error\":{\"message\":\"x\"}}\n",
            b"{\"type\":\"turn.started\"}\n{\"type\":\"item.completed\",\"item\":{\"type\":\"agent_message\",\"text\":\"no id\"}}\n",
            b"Compiling foo v0.1.0\nFinished\n",
            b"{\"level\":\"info\",\"msg\":\"hi\"}\n",
            b"{\"type\":\"something\",\"session_id\":\"x\"}\n",
            b"{\"type\":\"result\"}\n{\"type\":\"item.started\"}\n",
            b"\xff\xfe{not json\n\0\0\n",
            b"[1,2,3]\n{\"type\":\"assistant\"}\n",
        ];
        for input in inputs {
            let mut s = summarizer();
            feed(&mut s, input, 3);
            assert_eq!(s.summary(), None, "{:?}", String::from_utf8_lossy(input));
        }
    }

    #[test]
    fn an_oversized_line_is_skipped_and_parsing_resumes_after_it() {
        let mut s = summarizer();
        let mut big = br#"{"type":"assistant","session_id":"s","message":{"content":[{"type":"tool_use","id":"big","name":"Write","input":{"file_path":"/work/repo/huge","content":""#.to_vec();
        big.extend(std::iter::repeat_n(b'x', MAX_LINE_BYTES));
        big.extend_from_slice(b"\"}}]}}\n");
        for chunk in big.chunks(64 * 1024) {
            s.push(chunk);
        }
        assert_eq!(s.summary(), None);
        s.push(CODEX.lines().nth(3).unwrap().as_bytes());
        s.push(b"\n");
        // The oversized Claude line set no format, so Codex is accepted.
        assert_eq!(s.summary().as_deref(), Some("1 tool call · running ls"));
    }

    #[test]
    fn a_later_turn_replaces_the_previous_result() {
        let mut s = summarizer();
        s.push(CLAUDE.as_bytes());
        assert_eq!(
            s.summary().as_deref(),
            Some("Fixed the off-by-one in foo.rs.")
        );
        s.push(
            br#"{"type":"assistant","session_id":"s1","message":{"content":[{"type":"tool_use","id":"toolu_9","name":"Read","input":{"file_path":"/work/repo/b.rs"}}]}}
"#,
        );
        assert_eq!(s.summary().as_deref(), Some("4 tool calls · reading b.rs"));

        let mut s = summarizer();
        s.push(CODEX.as_bytes());
        assert_eq!(s.summary().as_deref(), Some("ok"));
        s.push(b"{\"type\":\"turn.started\"}\n");
        assert_eq!(
            s.summary().as_deref(),
            Some("3 tool calls · using github.get_issue")
        );
    }

    #[test]
    fn a_tool_input_with_non_string_fields_is_still_counted() {
        let mut s = summarizer();
        s.push(
            br#"{"type":"assistant","session_id":"s","message":{"content":[{"type":"tool_use","id":"t1","name":"mcp__fs__read","input":{"path":["a","b"],"command":{"x":1}}}]}}
"#,
        );
        assert_eq!(
            s.summary().as_deref(),
            Some("1 tool call · using mcp__fs__read")
        );
    }

    #[test]
    fn line_splitter_handles_split_and_overlong_lines() {
        let mut lines = Vec::new();
        let mut sp = LineSplitter::default();
        sp.push(b"ab", |l| lines.push(l.to_vec()));
        sp.push(b"c\nd", |l| lines.push(l.to_vec()));
        sp.push(b"\n\ne", |l| lines.push(l.to_vec()));
        sp.finish(|l| lines.push(l.to_vec()));
        assert_eq!(
            lines,
            vec![b"abc".to_vec(), b"d".to_vec(), b"".to_vec(), b"e".to_vec()]
        );
    }

    #[test]
    fn command_program_keeps_only_the_program_name() {
        assert_eq!(
            command_program("cargo test --all").as_deref(),
            Some("cargo")
        );
        assert_eq!(command_program("/bin/zsh -lc ls").as_deref(), Some("ls"));
        assert_eq!(
            command_program("bash -c 'TOKEN=x /usr/bin/git push'").as_deref(),
            Some("git")
        );
        assert_eq!(
            command_program("FOO=1 BAR=2 make review").as_deref(),
            Some("make")
        );
        assert_eq!(
            command_program(r"C:\tools\node.exe x.js").as_deref(),
            Some("node")
        );
        assert_eq!(command_program("bash").as_deref(), Some("bash"));
        assert_eq!(command_program("   "), None);
        assert_eq!(command_program("A=1"), None);
    }

    #[test]
    fn display_path_is_relative_under_cwd_and_one_line() {
        let cwd = Path::new("/work/repo");
        assert_eq!(display_path("/work/repo/src/a.rs", Some(cwd)), "src/a.rs");
        assert_eq!(
            display_path("/elsewhere/a.rs", Some(cwd)),
            "/elsewhere/a.rs"
        );
        assert_eq!(display_path("/work/repo", Some(cwd)), "/work/repo");
        assert_eq!(display_path("a\nb", None), "a b");
    }

    #[test]
    fn throttle_spaces_updates_and_skips_unchanged_ones() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let some = |s: &str| Some(s.to_string());
        let mut t = Throttle::default();
        assert_eq!(t.take(at(0), None), None);
        assert_eq!(t.take(at(0), some("a")), some("a"));
        // Changed, but too soon.
        assert_eq!(t.take(at(4), some("b")), None);
        assert_eq!(t.take(at(5), some("b")), some("b"));
        // Unchanged: never re-sent, however long it has been.
        assert_eq!(t.take(at(60), some("b")), None);
        assert_eq!(t.take(at(61), some("c")), some("c"));
        // The final flush ignores the interval but not the dedupe.
        assert_eq!(t.take_final(some("c")), None);
        assert_eq!(t.take_final(some("d")), some("d"));
        assert_eq!(t.take_final(None), None);
    }
}
