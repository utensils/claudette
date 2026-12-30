//! The phone's Inbox (#1184): what needs the user, what is running, and
//! when either changes, across every workspace on this host.
//!
//! Both hosts serve `get_inbox` ([`crate::model::capabilities::inbox`])
//! from this module. Each host only copies its in-memory agent map into
//! host-neutral [`LiveSession`]s; everything else (classifying prompts,
//! naming workspaces, ordering, counting, scoping, change detection) is
//! here, so the desktop and the headless server answer the same way.
//!
//! # Contract for clients
//!
//! - `get_inbox` returns a full snapshot ([`InboxFeed`]), never a delta. A
//!   client refetches after every reconnect and on every
//!   [`INBOX_CHANGED_EVENT`]; nothing is lost if events are missed.
//! - A needs-you item's `id` (`<chat_session_id>:<tool_use_id>`) is stable
//!   for as long as the prompt waits, so a refetch never duplicates it.
//! - [`INBOX_CHANGED_EVENT`] carries only `{"workspace_id"}`: it says
//!   "refetch", nothing else. Bursts are coalesced per workspace.
//! - Answering an item that is already gone fails with an error that
//!   [`is_no_longer_pending`] recognises.
//!
//! # Sources
//!
//! Questions, plans and permission prompts all live in the hosts'
//! in-memory `pending_permissions` maps (the attention model is derived
//! from them and never persisted). On the desktop that map holds only
//! interactive prompts (`AskUserQuestion`, `ExitPlanMode`, Codex approval
//! requests, Claudette MCP `ask_user` / `request_review`) and the off-list
//! tool requests of a standard session ([`crate::tool_requests`]); other
//! Claude tool permissions are decided by the session's permission level and
//! never wait for anyone. The headless server holds the same ones.

mod tracker;

pub use tracker::{ChangeDetector, InboxTracker};

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::OpsError;
use crate::agent::{is_codex_approval_tool_name, strip_subagent_run_id};
use crate::db::Database;

/// The change event's name. Its payload is `{"workspace_id": "..."}`.
pub const INBOX_CHANGED_EVENT: &str = "inbox-changed";

/// How often a host samples its agent map for changes.
pub const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(250);

/// A prompt waiting in a live session, as a host holds it in memory.
#[derive(Debug, Clone, PartialEq)]
pub struct LivePending {
    pub tool_use_id: String,
    pub tool_name: String,
    /// The tool's input. Hosts may pass `Value::Null` when only ids are
    /// needed (change detection).
    pub input: Value,
}

/// One chat session in a host's in-memory agent map.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveSession {
    pub chat_session_id: String,
    pub workspace_id: String,
    /// An agent process is running a turn.
    pub running: bool,
    pub pending: Vec<LivePending>,
}

/// What a needs-you item asks for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    /// `AskUserQuestion`: answer with `submit_agent_answer`.
    Question,
    /// `ExitPlanMode`: answer with `submit_plan_approval`.
    Plan,
    /// Any other tool waiting for approval: `submit_agent_approval`.
    #[default]
    Permission,
}

impl ItemKind {
    pub fn of_tool(tool_name: &str) -> Self {
        match tool_name {
            "AskUserQuestion" => ItemKind::Question,
            "ExitPlanMode" => ItemKind::Plan,
            _ => ItemKind::Permission,
        }
    }

    /// The RPC that answers an item of this kind.
    pub fn answer_method(self) -> &'static str {
        match self {
            ItemKind::Question => "submit_agent_answer",
            ItemKind::Plan => "submit_plan_approval",
            ItemKind::Permission => "submit_agent_approval",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct QuestionOption {
    pub label: String,
    #[serde(default)]
    pub description: Option<String>,
    /// Only when an ACP agent asks a permission as a question: the option's
    /// id, which `submit_agent_answer` takes, and its kind (as in
    /// [`PermissionOption`]). Left out for every other question.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub option_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Question {
    pub question: String,
    #[serde(default)]
    pub header: Option<String>,
    #[serde(default)]
    pub multi_select: bool,
    #[serde(default)]
    pub options: Vec<QuestionOption>,
    /// The agent can do without an answer (an ACP elicitation field its
    /// schema does not require). Left out when false, so other agents'
    /// questions are unchanged on the wire.
    #[serde(default, skip_serializing_if = "is_false")]
    pub optional: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// One of an ACP permission request's options, as the desktop's approval
/// card reads it (`acpOptions[]`): its id and kind, passed through as
/// the agent sent them; the phone decides which one Allow sends, by the
/// same rule as its chat screen. The name comes along only when nothing
/// allows the request once: the user then has to choose by name (D103).
/// Otherwise the phone does not show it, and some agents put part of the
/// command in it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PermissionOption {
    pub option_id: String,
    /// `allow_once`, `allow_always`, `reject_once`, `reject_always`, or a
    /// kind this host does not know (kept as sent; empty when the agent gave
    /// none).
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// One thing waiting for the user.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NeedsYouItem {
    /// `<chat_session_id>:<tool_use_id>`: stable while the prompt waits.
    pub id: String,
    pub kind: ItemKind,
    pub workspace_id: String,
    pub workspace_name: String,
    pub repository_id: String,
    pub repository_name: String,
    pub chat_session_id: String,
    pub chat_session_name: String,
    /// The id the answer RPC takes, with `chat_session_id`.
    pub tool_use_id: String,
    pub tool_name: String,
    /// `submit_agent_answer`, `submit_plan_approval` or `submit_agent_approval`.
    pub answer_method: String,
    /// When this host first saw the prompt waiting (Unix ms).
    pub waiting_since: i64,
    /// Questions only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub questions: Option<Vec<Question>>,
    /// Plans only: numbered (or checklist) steps in the plan text, when any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_count: Option<u32>,
    /// Plans only: the `.claude/plans/*.md` file the plan names, when any.
    /// Blank for callers scoped to part of the machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_file_path: Option<String>,
    /// Permissions only: everything the user would approve, uncut
    /// ([`permission_request`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// Permissions only: the ACP permission options the agent offered.
    /// Left out for every other agent. Empty: the ACP agent offered none that
    /// can be chosen, so the request can only be denied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_options: Option<Vec<PermissionOption>>,
}

/// The tool a running agent used last.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LatestTool {
    pub name: String,
    #[serde(default)]
    pub target: Option<String>,
}

/// One running agent.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RunningItem {
    pub workspace_id: String,
    pub workspace_name: String,
    pub repository_id: String,
    pub repository_name: String,
    pub chat_session_id: String,
    pub chat_session_name: String,
    /// When this host first saw the run (Unix ms).
    pub started_at: i64,
    #[serde(default)]
    pub latest_tool: Option<LatestTool>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspaceCounts {
    pub workspace_id: String,
    pub running: u32,
    pub needs_you: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct InboxSummary {
    pub running: u32,
    pub needs_you: u32,
    /// This host's clock (Unix ms), to place `waiting_since` and
    /// `started_at` on the phone's clock.
    pub server_time: i64,
    /// Per-workspace counts, sorted by `workspace_id`. Workspaces with
    /// nothing running or waiting are left out.
    pub workspaces: Vec<WorkspaceCounts>,
}

/// The `get_inbox` result.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct InboxFeed {
    /// Newest first.
    pub needs_you: Vec<NeedsYouItem>,
    /// Most recently started first.
    pub running: Vec<RunningItem>,
    pub summary: InboxSummary,
}

/// `get_inbox` params.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct InboxParams {
    /// Only the summary: no database reads, empty lists. For the Pair
    /// screen, which asks every saved machine.
    #[serde(default)]
    pub summary_only: bool,
}

impl InboxParams {
    pub fn from_value(params: &Value) -> Result<Self, OpsError> {
        if params.is_null() {
            return Ok(Self::default());
        }
        serde_json::from_value(params.clone())
            .map_err(|e| OpsError::Validation(format!("invalid get_inbox params: {e}")))
    }
}

/// Unix time in milliseconds.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// The summary of `live`: counts only, no database.
pub fn summary(live: &[LiveSession], now: i64) -> InboxSummary {
    let mut by_ws: BTreeMap<&str, WorkspaceCounts> = BTreeMap::new();
    for s in live {
        if !s.running && s.pending.is_empty() {
            continue;
        }
        let counts = by_ws
            .entry(s.workspace_id.as_str())
            .or_insert_with(|| WorkspaceCounts {
                workspace_id: s.workspace_id.clone(),
                running: 0,
                needs_you: 0,
            });
        counts.running += u32::from(s.running);
        counts.needs_you += s.pending.len() as u32;
    }
    let workspaces: Vec<WorkspaceCounts> = by_ws.into_values().collect();
    InboxSummary {
        running: workspaces.iter().map(|w| w.running).sum(),
        needs_you: workspaces.iter().map(|w| w.needs_you).sum(),
        server_time: now,
        workspaces,
    }
}

/// Serve `get_inbox` over a host's live sessions.
pub fn get_inbox(
    db_path: &std::path::Path,
    live: &[LiveSession],
    tracker: &InboxTracker,
    params: &Value,
) -> Result<Value, OpsError> {
    let params = InboxParams::from_value(params)?;
    let now = now_ms();
    // Insert-only: a snapshot older than the watcher's last sample must
    // not erase stamps (the watcher alone forgets what is gone).
    tracker.stamp(live, now);
    let feed = if params.summary_only {
        InboxFeed {
            needs_you: Vec::new(),
            running: Vec::new(),
            summary: summary(live, now),
        }
    } else {
        let db = Database::open(db_path).map_err(OpsError::Db)?;
        build_feed(&db, live, tracker, now)?
    };
    serde_json::to_value(feed).map_err(|e| OpsError::Other(e.to_string()))
}

/// Names the feed shows, looked up once per call.
struct Names {
    workspaces: HashMap<String, (String, String)>,
    repositories: HashMap<String, String>,
}

impl Names {
    fn load(db: &Database) -> Result<Self, OpsError> {
        let workspaces = db
            .list_workspaces()
            .map_err(OpsError::Db)?
            .into_iter()
            .map(|w| (w.id, (w.name, w.repository_id)))
            .collect();
        let repositories = db
            .list_repositories()
            .map_err(OpsError::Db)?
            .into_iter()
            .map(|r| (r.id, r.name))
            .collect();
        Ok(Self {
            workspaces,
            repositories,
        })
    }

    /// `(workspace_name, repository_id, repository_name)`. A workspace the
    /// database no longer has keeps its id with empty names.
    fn workspace(&self, id: &str) -> (String, String, String) {
        match self.workspaces.get(id) {
            Some((name, repo)) => (
                name.clone(),
                repo.clone(),
                self.repositories.get(repo).cloned().unwrap_or_default(),
            ),
            None => Default::default(),
        }
    }
}

/// The full feed over `live`.
pub fn build_feed(
    db: &Database,
    live: &[LiveSession],
    tracker: &InboxTracker,
    now: i64,
) -> Result<InboxFeed, OpsError> {
    let names = Names::load(db)?;
    let mut needs_you = Vec::new();
    let mut running = Vec::new();
    for s in live {
        if !s.running && s.pending.is_empty() {
            continue;
        }
        let (workspace_name, repository_id, repository_name) = names.workspace(&s.workspace_id);
        let chat_session_name = db
            .get_chat_session(&s.chat_session_id)
            .map_err(OpsError::Db)?
            .map(|c| c.name)
            .unwrap_or_default();
        for p in &s.pending {
            let kind = ItemKind::of_tool(&p.tool_name);
            let mut item = NeedsYouItem {
                id: format!("{}:{}", s.chat_session_id, p.tool_use_id),
                kind,
                workspace_id: s.workspace_id.clone(),
                workspace_name: workspace_name.clone(),
                repository_id: repository_id.clone(),
                repository_name: repository_name.clone(),
                chat_session_id: s.chat_session_id.clone(),
                chat_session_name: chat_session_name.clone(),
                tool_use_id: p.tool_use_id.clone(),
                tool_name: p.tool_name.clone(),
                answer_method: kind.answer_method().to_string(),
                waiting_since: tracker
                    .waiting_since(&s.chat_session_id, &p.tool_use_id)
                    .unwrap_or(now),
                questions: None,
                step_count: None,
                plan_file_path: None,
                target: None,
                permission_options: None,
            };
            match kind {
                ItemKind::Question => item.questions = Some(questions_of(&p.input)),
                ItemKind::Plan => {
                    let text = p.input.get("plan").and_then(Value::as_str).unwrap_or("");
                    item.step_count = plan_step_count(text);
                    item.plan_file_path = plan_file_path(&p.input);
                }
                ItemKind::Permission => {
                    item.target = permission_request(&p.tool_name, &p.input);
                    item.permission_options = permission_options_of(&p.input);
                }
            }
            needs_you.push(item);
        }
        if s.running {
            running.push(RunningItem {
                workspace_id: s.workspace_id.clone(),
                workspace_name,
                repository_id,
                repository_name,
                chat_session_id: s.chat_session_id.clone(),
                chat_session_name,
                started_at: tracker.running_since(&s.chat_session_id).unwrap_or(now),
                latest_tool: tracker.latest_tool(&s.chat_session_id),
            });
        }
    }
    // Newest first; ties broken by id so a refetch orders identically.
    needs_you.sort_by(|a, b| {
        b.waiting_since
            .cmp(&a.waiting_since)
            .then_with(|| a.id.cmp(&b.id))
    });
    running.sort_by(|a, b| {
        b.started_at
            .cmp(&a.started_at)
            .then_with(|| a.chat_session_id.cmp(&b.chat_session_id))
    });
    Ok(InboxFeed {
        needs_you,
        running,
        summary: summary(live, now),
    })
}

/// The questions of an `AskUserQuestion` input. Malformed entries are
/// skipped rather than failing the whole feed.
pub fn questions_of(input: &Value) -> Vec<Question> {
    let Some(list) = input.get("questions").and_then(Value::as_array) else {
        return Vec::new();
    };
    let permission = crate::agent::is_antigravity_acp_control_input(input);
    list.iter()
        .filter_map(|q| {
            let question = q.get("question").and_then(Value::as_str)?.to_string();
            let options = q
                .get("options")
                .and_then(Value::as_array)
                .map(|opts| {
                    opts.iter()
                        .filter_map(|o| {
                            let text = |key| o.get(key).and_then(Value::as_str).map(String::from);
                            Some(QuestionOption {
                                label: text("label")?,
                                description: text("description"),
                                option_id: text("optionId").filter(|_| permission),
                                kind: text("kind").filter(|_| permission),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Some(Question {
                question,
                header: q.get("header").and_then(Value::as_str).map(String::from),
                multi_select: q
                    .get("multiSelect")
                    .or_else(|| q.get("multi_select"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                options,
                optional: q.get("optional").and_then(Value::as_bool).unwrap_or(false),
            })
        })
        .collect()
}

/// The ACP permission options of a permission prompt's input
/// (`acpOptions`, see `agent::acp::protocol`): id and kind of each, the name
/// of the ones to choose from when nothing allows the request once, and
/// nothing else from the option or the input. An option without a non-blank
/// string id is skipped, as the desktop's card skips it, and one without a
/// kind unless it is one to choose from. `None` when no ACP agent asks.
pub fn permission_options_of(input: &Value) -> Option<Vec<PermissionOption>> {
    if !crate::agent::is_antigravity_acp_control_input(input) {
        return None;
    }
    let options = input.get("acpOptions").unwrap_or(&Value::Null);
    let list = options.as_array().map(Vec::as_slice).unwrap_or_default();
    let named = crate::agent::acp_allow_once_id(options).is_none();
    let text = |o: &Value, key: &str| {
        o.get(key)
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(String::from)
    };
    let options = list
        .iter()
        .filter_map(|o| {
            let option_id = text(o, "optionId")?;
            Some(PermissionOption {
                option_id,
                kind: text(o, "kind").or(named.then(String::new))?,
                name: text(o, "name").filter(|_| named && crate::agent::acp_option_grants(o)),
            })
        })
        .collect();
    Some(options)
}

/// The number of steps in a plan: its numbered items (`1.` / `1)`), or
/// failing that its checklist items (`- [ ]`). `None` when it has neither.
pub fn plan_step_count(plan: &str) -> Option<u32> {
    let numbered = plan
        .lines()
        .filter(|l| {
            let t = l.trim_start();
            let digits = t.chars().take_while(char::is_ascii_digit).count();
            digits > 0
                && l.len() - t.len() <= 3
                && matches!(t[digits..].chars().next(), Some('.' | ')'))
                && t[digits + 1..].starts_with(' ')
        })
        .count();
    if numbered > 0 {
        return Some(numbered as u32);
    }
    let checklist = plan
        .lines()
        .filter(|l| {
            let t = l.trim_start();
            ["- [ ]", "- [x]", "* [ ]", "* [x]"]
                .iter()
                .any(|p| t.starts_with(p))
        })
        .count();
    (checklist > 0).then_some(checklist as u32)
}

/// The `.claude/plans/*.md` path an `ExitPlanMode` input names, as the
/// desktop finds it (`planFilePath`, else the first such path in the text).
pub fn plan_file_path(input: &Value) -> Option<String> {
    if let Some(p) = input
        .get("planFilePath")
        .or_else(|| input.get("plan_file_path"))
        .and_then(Value::as_str)
        .filter(|p| !p.is_empty())
    {
        return Some(p.to_string());
    }
    let text = input.get("plan").and_then(Value::as_str)?;
    let marker = "/.claude/plans/";
    let at = text.find(marker)?;
    let start = text[..at]
        .rfind(|c: char| c.is_whitespace() || matches!(c, '(' | '"' | '`'))
        .map_or(0, |i| i + 1);
    let rest = &text[at + marker.len()..];
    let end = rest.find(".md")?;
    let name = &rest[..end];
    if name.is_empty() || name.contains(['/', '\n', '\r', ' ']) {
        return None;
    }
    let path = &text[start..at + marker.len() + end + 3];
    path.starts_with('/').then(|| path.to_string())
}

/// Input keys naming what a tool acts on, most specific first.
const TARGET_KEYS: &[&str] = &[
    "command",
    "file_path",
    "notebook_path",
    "path",
    "url",
    "pattern",
    "query",
];

/// Longest target shown, in characters.
const TARGET_MAX_CHARS: usize = 200;

/// What a tool input acts on: its command, file, path, URL or pattern.
pub fn tool_target(input: &Value) -> Option<String> {
    TARGET_KEYS
        .iter()
        .find_map(|k| input.get(*k).and_then(target_text))
}

/// What a permission prompt asks to do, uncut, because it is what the user
/// approves: the command for Bash, and for any other Claude tool the whole
/// input as sent (as on the desktop's approval card). A Codex or ACP request
/// names its command or path, with the agent's security warning if it has one;
/// without either, whatever else it says.
///
/// Decided by the tool's name, never by keys of the input: an agent chooses
/// those, and could otherwise pick the short form for a call it wants hidden.
/// ACP approvals use the Codex tool names.
pub fn permission_request(tool_name: &str, input: &Value) -> Option<String> {
    if tool_name == "Bash" {
        return input.get("command").and_then(full_text);
    }
    let mut shown = strip_subagent_run_id(input);
    if is_codex_approval_tool_name(tool_name) {
        let target = TARGET_KEYS
            .iter()
            .find_map(|k| input.get(*k).and_then(full_text));
        if let Some(target) = target {
            let warning = input.get("securityWarning").and_then(full_text);
            return Some(match warning {
                Some(warning) => format!("{target}\n\n{warning}"),
                None => target,
            });
        }
        if let Value::Object(fields) = &mut shown {
            fields.retain(|key, _| !key.starts_with("acp") && !key.starts_with("codex"));
        }
    }
    match &shown {
        Value::Object(fields) if !fields.is_empty() => serde_json::to_string_pretty(&shown).ok(),
        _ => None,
    }
}

fn target_text(v: &Value) -> Option<String> {
    full_text(v).map(|s| s.chars().take(TARGET_MAX_CHARS).collect())
}

fn full_text(v: &Value) -> Option<String> {
    let s = match v {
        Value::String(s) => s.clone(),
        // Codex sends argv arrays.
        Value::Array(parts) => parts
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(" "),
        _ => return None,
    };
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    Some(s.to_string())
}

/// The fields of a needs-you item a scoped caller receives. Left out: the
/// plan file's host path (only Owners on the whole machine may read it).
const SCOPED_ITEM_FIELDS: &[&str] = &[
    "id",
    "kind",
    "workspace_id",
    "workspace_name",
    "repository_id",
    "repository_name",
    "chat_session_id",
    "chat_session_name",
    "tool_use_id",
    "tool_name",
    "answer_method",
    "waiting_since",
    "questions",
    "step_count",
    "target",
    "permission_options",
];

const SCOPED_RUNNING_FIELDS: &[&str] = &[
    "workspace_id",
    "workspace_name",
    "repository_id",
    "repository_name",
    "chat_session_id",
    "chat_session_name",
    "started_at",
    "latest_tool",
];

/// A `get_inbox` result narrowed to the workspaces `in_scope` accepts:
/// rebuilt from known fields only, items without a workspace dropped, and
/// the summary counted again from what is left. Anything that is not a
/// feed becomes an empty feed.
pub fn filter_for_scope(result: Value, in_scope: impl Fn(&str) -> bool) -> Value {
    let keep = |item: &Value| {
        item.get("workspace_id")
            .and_then(Value::as_str)
            .is_some_and(&in_scope)
    };
    let project = |key: &str, fields: &[&str]| -> Vec<Value> {
        result
            .get(key)
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter(|i| keep(i))
                    .filter_map(Value::as_object)
                    .map(|obj| {
                        let kept: Map<String, Value> = obj
                            .iter()
                            .filter(|(k, _)| fields.contains(&k.as_str()))
                            .map(|(k, v)| (k.clone(), v.clone()))
                            .collect();
                        Value::Object(kept)
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    let needs_you = project("needs_you", SCOPED_ITEM_FIELDS);
    let running = project("running", SCOPED_RUNNING_FIELDS);
    let summary = result.get("summary");
    let workspaces: Vec<Value> = summary
        .and_then(|s| s.get("workspaces"))
        .and_then(Value::as_array)
        .map(|ws| {
            ws.iter()
                .filter(|w| keep(w))
                .map(|w| {
                    json!({
                        "workspace_id": w.get("workspace_id").cloned().unwrap_or(Value::Null),
                        "running": w.get("running").and_then(Value::as_u64).unwrap_or(0),
                        "needs_you": w.get("needs_you").and_then(Value::as_u64).unwrap_or(0),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let total = |key: &str| -> u64 {
        workspaces
            .iter()
            .map(|w| w.get(key).and_then(Value::as_u64).unwrap_or(0))
            .sum()
    };
    json!({
        "needs_you": needs_you,
        "running": running,
        "summary": {
            "running": total("running"),
            "needs_you": total("needs_you"),
            "server_time": summary
                .and_then(|s| s.get("server_time"))
                .cloned()
                .unwrap_or(json!(0)),
            "workspaces": workspaces,
        },
    })
}

/// The [`INBOX_CHANGED_EVENT`] payload.
pub fn changed_payload(workspace_id: &str) -> Value {
    json!({ "workspace_id": workspace_id })
}

/// Whether an error from `submit_agent_answer`, `submit_plan_approval` or
/// `submit_agent_approval` means the prompt is no longer pending (answered
/// from another client, or its session ended), as opposed to a failure
/// worth retrying. Both hosts word these the same way:
///
/// - `No pending permission request for tool_use_id ...` (both hosts)
/// - `No pending MCP interaction for tool_use_id ...` (desktop, Claudette
///   MCP prompts)
/// - `Session not found` (the chat has no agent session at all)
/// - `Agent session is not active` (its agent process is gone; the
///   prompt can never be answered)
///
/// A client that sees one drops the item and refetches the feed.
pub fn is_no_longer_pending(error: &str) -> bool {
    error.starts_with("No pending permission request for tool_use_id ")
        || error.starts_with("No pending MCP interaction for tool_use_id ")
        || error == "Session not found"
        || error == "Agent session is not active"
}

#[cfg(test)]
mod tests;
