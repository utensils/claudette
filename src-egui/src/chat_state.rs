//! UI-side agent state (pending prompts, subagents, processes, backends,
//! slash commands, session directories) and the composer's pure helpers:
//! slash-command filtering, `/add-dir` parsing, collapsed paste tokens and
//! the queued-prompt FIFO. All UI-only: nothing here is persisted.

pub mod edits;
pub mod find;
pub mod gallery;
pub mod history;
pub mod input;
pub(crate) mod launch;
pub mod mention;
pub(crate) mod plan_file;
pub(crate) mod remote_control;
pub mod sign_in;
pub mod steps;
pub mod tasks;

use std::collections::{HashMap, VecDeque};
use std::time::Instant;

use claudette::agent_backend::AgentBackendConfig;
use claudette::model::{ChildRun, SubagentRun};
use claudette::slash_commands::SlashCommand;

use crate::backend::{
    BackendGates, ComposerAttachment, DirOp, PromptInfo, PromptKind, TurnOptions,
};
use crate::ui::agent_status::AgentState;
use crate::views::chat::model_picker::{self, PickerModel};
use std::sync::Arc;

/// A pending card and when it arrived.
#[derive(Debug, Clone)]
pub struct PromptEntry {
    pub workspace_id: String,
    pub info: PromptInfo,
    pub received: Instant,
}

/// Form state of one card (selections, free text, feedback).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PromptForm {
    /// Selected option indices per question.
    pub selected: HashMap<usize, Vec<usize>>,
    /// The free-text "Other" answer per question.
    pub other: HashMap<usize, String>,
    /// Plan feedback / permission note.
    pub feedback: String,
    pub show_plan: bool,
    pub plan_path: Option<String>,
    pub preview: plan_file::Preview,
    pub editing_feedback: bool,
    pub submitted: bool,
    /// The question shown when a card asks several.
    pub current: usize,
}

pub fn direct_plan(input: &serde_json::Value) -> Option<&str> {
    ["codexPlanContent", "plan"].iter().find_map(|key| {
        input
            .get(key)?
            .as_str()
            .filter(|text| !text.trim().is_empty())
    })
}

/// A link is a hint, never read authority. Look at the current turn before
/// falling back to a plan written earlier in the same session.
pub fn plan_path(
    live: Option<&crate::state::LiveTurn>,
    transcript: Option<&crate::state::Transcript>,
) -> Option<String> {
    use crate::state::LiveSegment;
    fn find(text: &str) -> Option<String> {
        if !text.contains("plans") {
            return None;
        }
        text.split(|c: char| {
            c.is_whitespace()
                || matches!(c, '"' | '\'' | '\u{60}' | '(' | ')' | '<' | '>' | '[' | ']')
        })
        .rev()
        .find_map(|token| {
            let token = token.trim_end_matches(['.', ',', ':', ';']);
            if !(token.ends_with(".md")
                && (token.contains("/plans/") || token.contains("\\plans\\")))
            {
                return None;
            }
            let path = std::path::Path::new(token);
            claudette::agent_files::looks_like_agent_file(path).then(|| token.to_string())
        })
    }
    live.and_then(|l| {
        l.segments.iter().rev().find_map(|seg| match seg {
            LiveSegment::Text(s) => find(s),
            LiveSegment::Tool(tool) => find(&tool.input).or_else(|| find(tool.result.as_deref()?)),
            LiveSegment::Thinking(_) | LiveSegment::Note(_) | LiveSegment::Steering { .. } => None,
        })
    })
    .or_else(|| {
        let history = transcript?;
        history
            .messages
            .iter()
            .rev()
            .filter(|m| m.role == claudette::model::ChatRole::Assistant)
            .find_map(|m| find(&m.content))
            .or_else(|| {
                history
                    .turns
                    .iter()
                    .rev()
                    .flat_map(|t| t.activities.iter().rev())
                    .find_map(|a| find(&a.input_json).or_else(|| find(&a.result_text)))
            })
    })
}

/// An advisor consultation's answer.
#[derive(Debug, Clone, PartialEq)]
pub struct AdvisorNote {
    pub text: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Default)]
pub struct AgentUi {
    pub(crate) sign_in: sign_in::SignIn,
    pub(crate) remote_controls: HashMap<String, crate::backend::turn::remote_control::Status>,
    pub rollback: Option<history::Dialog>,
    pub restored_draft: Option<String>,
    pub forking: std::collections::HashSet<String>,
    pub find: HashMap<String, find::Find>,
    pub prompts: HashMap<String, Vec<PromptEntry>>,
    pub forms: HashMap<String, PromptForm>,
    /// Plan answers on their way (`plan_replies`).
    pub plan_answers: HashMap<String, crate::plan_replies::Answer>,
    pub subagents: HashMap<String, Vec<SubagentRun>>,
    pub children: HashMap<String, Vec<ChildRun>>,
    pub descendants: HashMap<String, claudette::process_watch::ChildProcessSnapshot>,
    /// Version parsing and merging belong on a registry change, not on
    /// every repaint of a busy transcript.
    pub(crate) models: std::cell::OnceCell<Arc<[PickerModel]>>,
    pub backends: Vec<AgentBackendConfig>,
    pub gates: Option<BackendGates>,
    pub slash: HashMap<String, Vec<SlashCommand>>,
    pub(crate) slash_registry: crate::state_send::slash::registry::Registry,
    pub session_dirs: HashMap<String, Vec<String>>,
    pub advisors: HashMap<String, AdvisorNote>,
    /// Forks reuse tool ids. Keep cards and delayed notifications session-scoped.
    pub cards: HashMap<String, HashMap<String, crate::backend::turn::progress::Card>>,
    /// When each subagent was last asked to stop, by task.
    stopping: HashMap<String, Instant>,
    /// Final request's total and optional provider-reported capacity.
    pub context_tokens: HashMap<String, crate::backend::turn::usage::Context>,
    /// Harness label of each session's live process.
    pub harness: HashMap<String, &'static str>,
}

impl AgentUi {
    pub(crate) fn models(&self) -> Arc<[PickerModel]> {
        self.models
            .get_or_init(|| model_picker::registry(&self.backends, self.gates).into())
            .clone()
    }
    /// The context meter restarts from what a compaction left.
    pub(crate) fn compacted(&mut self, cs: &str, tokens: u64) {
        let after = crate::backend::turn::usage::Context::new(tokens);
        let entry = self.context_tokens.entry(cs.to_owned()).or_insert(after);
        entry.tokens = tokens;
    }

    pub fn card(&self, cs: &str, tool: &str) -> Option<&crate::backend::turn::progress::Card> {
        self.cards.get(cs)?.get(tool)
    }

    /// Asked to stop moments ago, so its button waits.
    pub fn stopping(&self, task: &str) -> bool {
        let asked = self.stopping.get(task);
        asked.is_some_and(|at| at.elapsed().as_secs() < 5)
    }

    /// Note the request and hand back the command that makes it.
    pub fn stop(&mut self, cs: &str, task_ids: Vec<String>) -> crate::backend::Command {
        self.stopping.retain(|_, at| at.elapsed().as_secs() < 5);
        for id in &task_ids {
            self.stopping.insert(id.clone(), Instant::now());
        }
        crate::backend::Command::StopAgents {
            chat_session_id: cs.to_owned(),
            task_ids,
        }
    }

    pub fn restore_cards(&mut self, cs: &str, turns: &[claudette::model::CompletedTurnData]) {
        use crate::backend::turn::progress::Card;
        for tool in turns.iter().flat_map(|turn| &turn.activities) {
            if !matches!(tool.tool_name.as_str(), "Workflow" | "Agent" | "Task") {
                continue;
            }
            let saved = Card::from_saved(tool);
            let cards = self.cards.entry(cs.to_owned()).or_default();
            // A late terminal event can reach us before an earlier
            // LoadMessages reply. Never roll it back to an in-flight row.
            if cards
                .get(&tool.tool_use_id)
                .is_none_or(|current| !current.finished() && saved.finished())
            {
                cards.insert(tool.tool_use_id.clone(), saved);
            }
        }
    }

    pub fn add_prompt(&mut self, workspace_id: String, chat_session_id: String, info: PromptInfo) {
        let list = self.prompts.entry(chat_session_id).or_default();
        if list.iter().any(|p| p.info.tool_use_id == info.tool_use_id) {
            return;
        }
        list.push(PromptEntry {
            workspace_id,
            info,
            received: Instant::now(),
        });
    }

    pub fn resolve_prompt(&mut self, chat_session_id: &str, tool_use_id: &str) {
        if let Some(list) = self.prompts.get_mut(chat_session_id) {
            list.retain(|p| p.info.tool_use_id != tool_use_id);
            if list.is_empty() {
                self.prompts.remove(chat_session_id);
            }
        }
        self.forms.remove(tool_use_id);
    }

    /// The attention glyph a session's pending prompts call for.
    pub fn attention(&self, chat_session_id: &str) -> Option<AgentState> {
        attention_of(self.prompts.get(chat_session_id)?.iter())
    }

    pub fn upsert_subagent(&mut self, run: SubagentRun) {
        let list = self.subagents.entry(run.session_id.clone()).or_default();
        match list.iter_mut().find(|r| {
            r.native.harness == run.native.harness && r.native.run_id == run.native.run_id
        }) {
            Some(slot) if slot.revision <= run.revision => *slot = run,
            Some(_) => {}
            None => list.push(run),
        }
    }

    /// The subagent run a tool call spawned, if the provider linked them.
    pub fn run_for_tool(&self, chat_session_id: &str, tool_use_id: &str) -> Option<&SubagentRun> {
        self.subagents
            .get(chat_session_id)?
            .iter()
            .find(|r| r.native.tool_use_id.as_deref() == Some(tool_use_id))
    }
}

/// Questions and permission requests need the user; a lone plan is "Plan
/// ready". Needs-you wins when both are pending.
pub fn attention_of<'a>(prompts: impl IntoIterator<Item = &'a PromptEntry>) -> Option<AgentState> {
    let mut result = None;
    for p in prompts {
        if p.info.kind != PromptKind::Plan {
            return Some(AgentState::NeedsYou);
        }
        result = Some(AgentState::Plan);
    }
    result
}

/// One row of the Agents panel's "Waiting on you" section.
#[derive(Debug, Clone, PartialEq)]
pub struct WaitingItem {
    pub workspace_id: String,
    pub chat_session_id: String,
    pub tool_use_id: String,
    pub state: AgentState,
    pub title: String,
}

/// Every pending prompt, oldest first (the one waiting longest on top).
pub fn waiting_on(ui: &AgentUi, workspace_id: Option<&str>) -> Vec<WaitingItem> {
    let mut all: Vec<(&String, &PromptEntry)> = ui
        .prompts
        .iter()
        .flat_map(|(cs, list)| list.iter().map(move |p| (cs, p)))
        .filter(|(_, p)| workspace_id.is_none_or(|w| p.workspace_id == w))
        .collect();
    all.sort_by_key(|(_, p)| p.received);
    all.into_iter()
        .map(|(cs, p)| WaitingItem {
            workspace_id: p.workspace_id.clone(),
            chat_session_id: cs.clone(),
            tool_use_id: p.info.tool_use_id.clone(),
            state: if p.info.kind == PromptKind::Plan {
                AgentState::Plan
            } else {
                AgentState::NeedsYou
            },
            title: prompt_title(&p.info),
        })
        .collect()
}

pub fn prompt_title(p: &PromptInfo) -> String {
    match p.kind {
        PromptKind::Plan if p.input.get("claudetteReview").is_some() => "Review requested".into(),
        PromptKind::Plan => crate::i18n::word!("chat", "plan_approval_label").into(),
        PromptKind::Question => p
            .input
            .pointer("/questions/0/question")
            .and_then(|q| q.as_str())
            .map(|q| q.to_string())
            .unwrap_or_else(|| crate::i18n::word!("chat", "agent_question_title").into()),
        PromptKind::Permission => format!("Approve {}", permission_tool_label(&p.tool_name)),
    }
}

pub fn permission_tool_label(tool: &str) -> &str {
    match tool {
        "CodexCommandApproval" => "command",
        "CodexFileChangeApproval" => "file change",
        "CodexPermissionsApproval" => "permissions",
        other => other,
    }
}

// ---------------------------------------------------------------------------
// Subagent rollups
// ---------------------------------------------------------------------------

pub fn run_state(status: Option<&str>) -> AgentState {
    match status {
        Some("running" | "starting" | "queued" | "resumed") | None => AgentState::Running,
        Some("completed" | "done") => AgentState::Done,
        Some(
            "failed" | "error" | "stopped" | "killed" | "disconnected" | "cancelled" | "canceled",
        ) => AgentState::Stopped,
        Some("blocked" | "needs_approval") => AgentState::NeedsYou,
        _ => AgentState::Idle,
    }
}

#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Rollup {
    pub running: usize,
    pub done: usize,
    pub failed: usize,
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn rollup(runs: &[SubagentRun]) -> Rollup {
    let mut r = Rollup::default();
    for run in runs {
        match run_state(run.native.status.as_deref()) {
            AgentState::Running | AgentState::NeedsYou => r.running += 1,
            AgentState::Done => r.done += 1,
            AgentState::Stopped => r.failed += 1,
            _ => {}
        }
    }
    r
}

/// Running first, then most recently updated.
#[cfg_attr(not(test), allow(dead_code))]
pub fn sorted_runs(runs: &[SubagentRun]) -> Vec<&SubagentRun> {
    let mut v: Vec<&SubagentRun> = runs.iter().collect();
    v.sort_by(|a, b| {
        let ra = run_state(a.native.status.as_deref()) == AgentState::Running;
        let rb = run_state(b.native.status.as_deref()) == AgentState::Running;
        rb.cmp(&ra).then_with(|| b.updated_at.cmp(&a.updated_at))
    });
    v
}

// ---------------------------------------------------------------------------
// Slash commands
// ---------------------------------------------------------------------------

/// The query of a leading `/command` being typed (no argument yet).
pub fn slash_query(text: &str) -> Option<&str> {
    let rest = text.strip_prefix('/')?;
    (!rest.contains(char::is_whitespace)).then_some(rest)
}

/// Commands matching `query`: name / alias prefix first (shorter names
/// first), then substring matches, then (3+ characters) description matches.
pub fn filter_slash<'a>(commands: &'a [SlashCommand], query: &str) -> Vec<&'a SlashCommand> {
    if query.is_empty() {
        return commands.iter().collect();
    }
    let q = query.to_ascii_lowercase();
    let mut scored: Vec<(u8, usize, &SlashCommand)> = commands
        .iter()
        .filter_map(|c| {
            let name = c.name.to_ascii_lowercase();
            let alias =
                |f: &dyn Fn(&str) -> bool| c.aliases.iter().any(|a| f(&a.to_ascii_lowercase()));
            let rank = if name.starts_with(&q) || alias(&|a| a.starts_with(&q)) {
                0
            } else if name.contains(&q) || alias(&|a| a.contains(&q)) {
                1
            } else if q.len() >= 3 && c.description.to_ascii_lowercase().contains(&q) {
                2
            } else {
                return None;
            };
            Some((rank, c.name.len(), c))
        })
        .collect();
    scored.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then(a.1.cmp(&b.1))
            .then(a.2.name.cmp(&b.2.name))
    });
    scored.into_iter().map(|(_, _, c)| c).collect()
}

/// `splitShellPaths`: whitespace-separated paths, honouring quotes and
/// backslash-escaped spaces.
pub fn split_shell_paths(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' && quote != Some('\'') {
            match chars.peek() {
                Some(&n @ (' ' | '"' | '\'' | '\\')) => {
                    cur.push(n);
                    chars.next();
                }
                _ => cur.push(ch),
            }
            continue;
        }
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else {
                cur.push(ch);
            }
            continue;
        }
        if ch == '"' || ch == '\'' {
            quote = Some(ch);
        } else if ch.is_whitespace() {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(ch);
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// `parseLeadingAddDir` + `parseAddDirArgs`. `Err` is the usage message.
pub fn parse_add_dir(input: &str) -> Option<Result<DirOp, &'static str>> {
    let t = input.trim_start();
    let rest = t
        .strip_prefix("/add-dir")
        .or_else(|| t.strip_prefix("@add-dir"))
        .or_else(|| {
            let lower = t.get(..8)?.to_ascii_lowercase();
            (lower == "/add-dir" || lower == "@add-dir").then(|| &t[8..])
        })?;
    if !(rest.is_empty() || rest.starts_with(char::is_whitespace)) {
        return None;
    }
    let tokens = split_shell_paths(rest.trim());
    let Some(head) = tokens.first().map(|h| h.to_ascii_lowercase()) else {
        return Some(Ok(DirOp::Pick));
    };
    Some(Ok(match head.as_str() {
        "list" | "ls" if tokens.len() == 1 => DirOp::List,
        "clear" | "reset" if tokens.len() == 1 => DirOp::Clear,
        "remove" | "rm" | "del" => {
            if tokens.len() < 2 {
                return Some(Err(crate::i18n::t("chat", "slash_add_dir_usage")));
            }
            DirOp::Remove(tokens[1..].to_vec())
        }
        _ => DirOp::Add(tokens),
    }))
}

/// `formatShortDirName`: the last two path segments.
pub fn short_dir(path: &str) -> String {
    let trimmed = path.trim_end_matches(['/', '\\']);
    let parts: Vec<&str> = trimmed
        .split(['/', '\\'])
        .filter(|s| !s.is_empty())
        .collect();
    if parts.len() <= 2 {
        trimmed.to_string()
    } else {
        parts[parts.len() - 2..].join("/")
    }
}

// ---------------------------------------------------------------------------
// Collapsed pasted text
// ---------------------------------------------------------------------------

pub const PASTE_COLLAPSE_CHARS: usize = 500;
pub const PASTE_COLLAPSE_LINES: usize = 8;

pub fn should_collapse(text: &str) -> bool {
    text.chars().count() > PASTE_COLLAPSE_CHARS || text.lines().count() > PASTE_COLLAPSE_LINES
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PastedBlock {
    pub id: u32,
    pub text: String,
    /// The inline token standing in for the text in the draft. Kept, so a
    /// change of language never orphans it.
    token: String,
}

impl PastedBlock {
    pub fn new(id: u32, text: String) -> Self {
        let extra = text.lines().count().saturating_sub(1);
        let token = if extra >= PASTE_COLLAPSE_LINES {
            let args: &[(&str, &dyn std::fmt::Display)] = &[("index", &id), ("count", &extra)];
            crate::i18n::tf("chat", "pasted_text_token_lines", args)
        } else {
            let count = text.chars().count();
            let args: &[(&str, &dyn std::fmt::Display)] = &[("index", &id), ("count", &count)];
            crate::i18n::tf("chat", "pasted_text_token_chars", args)
        };
        Self { id, text, token }
    }

    pub fn marker(&self) -> &str {
        &self.token
    }
}

/// Replace every token still in the draft with its text. Blocks whose
/// token the user deleted are dropped.
pub fn expand_pasted(draft: &str, blocks: &[PastedBlock]) -> String {
    let mut out = draft.to_string();
    for b in blocks {
        out = out.replace(b.marker(), &b.text);
    }
    out
}

/// Drop blocks whose token is no longer in the draft.
pub fn prune_pasted(draft: &str, blocks: &mut Vec<PastedBlock>) {
    blocks.retain(|b| draft.contains(b.marker()));
}

// ---------------------------------------------------------------------------
// Queued prompts
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct QueuedPrompt {
    pub id: u64,
    pub text: String,
    pub options: TurnOptions,
    pub attachments: Vec<ComposerAttachment>,
    /// Queued by an agent shell's IPC send: still not the owner's when it
    /// finally runs.
    pub from_agent: bool,
    pub cli: crate::backend::CliSend,
}

#[derive(Debug, Clone, PartialEq)]
pub struct QueueDraft {
    pub id: u64,
    pub text: String,
    pub refs: Vec<crate::doc_refs::MessageRef>,
}

/// A session's follow-ups, sent one at a time when each turn ends.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PromptQueue {
    pub items: VecDeque<QueuedPrompt>,
    /// Stop holds follow-ups until an explicit send.
    pub paused: bool,
    /// Keep the original entry until the agent has accepted it.
    pub steering: Option<u64>,
    pub editing: Option<QueueDraft>,
    next_id: u64,
}

impl PromptQueue {
    #[cfg(test)]
    pub fn push(
        &mut self,
        text: String,
        options: TurnOptions,
        attachments: Vec<ComposerAttachment>,
    ) -> u64 {
        self.push_with(text, options, attachments, false, Default::default())
    }

    /// [`Self::push`] with the send's provenance and CLI extras.
    pub fn push_with(
        &mut self,
        text: String,
        options: TurnOptions,
        attachments: Vec<ComposerAttachment>,
        from_agent: bool,
        cli: crate::backend::CliSend,
    ) -> u64 {
        self.next_id += 1;
        self.items.push_back(QueuedPrompt {
            id: self.next_id,
            text,
            options,
            attachments,
            from_agent,
            cli,
        });
        self.next_id
    }

    pub fn edit(&mut self, id: u64) -> bool {
        if self.steering == Some(id) || self.editing.is_some() {
            return false;
        }
        let Some(q) = self.items.iter().find(|q| q.id == id) else {
            return false;
        };
        let (text, refs) = crate::doc_refs::parse_message_refs(&q.text);
        self.editing = Some(QueueDraft { id, text, refs });
        true
    }

    pub fn save_edit(&mut self) -> bool {
        let Some(edit) = self.editing.as_ref() else {
            return false;
        };
        let Some(q) = self.items.iter_mut().find(|q| q.id == edit.id) else {
            return false;
        };
        if edit.text.trim().is_empty() && edit.refs.is_empty() && q.attachments.is_empty() {
            return false;
        }
        q.text = crate::doc_refs::compose_message_with_refs(edit.text.trim(), &edit.refs);
        self.editing = None;
        true
    }

    pub fn clear(&mut self) {
        self.items.retain(|q| Some(q.id) == self.steering);
        self.editing = None;
    }

    pub fn remove(&mut self, id: u64) -> Option<QueuedPrompt> {
        if self.steering == Some(id) {
            return None;
        }
        if self.editing.as_ref().is_some_and(|edit| edit.id == id) {
            self.editing = None;
        }
        let i = self.items.iter().position(|q| q.id == id)?;
        self.items.remove(i)
    }

    /// Move one to the front (Send now).
    pub fn promote(&mut self, id: u64) {
        if let Some(q) = self.remove(id) {
            self.items.push_front(q);
        }
    }

    /// The next prompt to send, once the session is idle with nothing
    /// waiting on the user.
    pub fn next_ready(&mut self, running: bool, prompts_pending: bool) -> Option<QueuedPrompt> {
        if running
            || prompts_pending
            || self.paused
            || self.editing.is_some()
            || self.steering.is_some()
        {
            return None;
        }
        self.items.pop_front()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn info(id: &str, kind: PromptKind) -> PromptInfo {
        PromptInfo {
            tool_use_id: id.into(),
            tool_name: match kind {
                PromptKind::Plan => "ExitPlanMode",
                PromptKind::Question => "AskUserQuestion",
                PromptKind::Permission => "Bash",
            }
            .into(),
            input: json!({"questions": [{"question": "Which db?"}]}),
            kind,
            via_mcp: false,
        }
    }

    #[test]
    fn prompts_drive_needs_you_and_plan_until_answered() {
        let mut ui = AgentUi::default();
        assert_eq!(ui.attention("cs"), None);
        ui.add_prompt("ws".into(), "cs".into(), info("p1", PromptKind::Plan));
        assert_eq!(ui.attention("cs"), Some(AgentState::Plan));
        ui.add_prompt("ws".into(), "cs".into(), info("q1", PromptKind::Question));
        // Duplicate deliveries are ignored.
        ui.add_prompt("ws".into(), "cs".into(), info("q1", PromptKind::Question));
        assert_eq!(ui.prompts["cs"].len(), 2);
        assert_eq!(ui.attention("cs"), Some(AgentState::NeedsYou));
        ui.forms.insert("q1".into(), PromptForm::default());
        ui.resolve_prompt("cs", "q1");
        assert!(!ui.forms.contains_key("q1"));
        assert_eq!(ui.attention("cs"), Some(AgentState::Plan));
        ui.resolve_prompt("cs", "p1");
        assert_eq!(ui.attention("cs"), None);
        assert!(ui.prompts.is_empty());
    }

    #[test]
    fn waiting_on_lists_oldest_first_and_filters_by_workspace() {
        let mut ui = AgentUi::default();
        ui.add_prompt("ws1".into(), "a".into(), info("p", PromptKind::Plan));
        std::thread::sleep(std::time::Duration::from_millis(2));
        ui.add_prompt("ws2".into(), "b".into(), info("q", PromptKind::Question));
        let all = waiting_on(&ui, None);
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].tool_use_id, "p");
        assert_eq!(all[0].state, AgentState::Plan);
        assert_eq!(all[1].title, "Which db?");
        let ws2 = waiting_on(&ui, Some("ws2"));
        assert_eq!(ws2.len(), 1);
        assert_eq!(ws2[0].state, AgentState::NeedsYou);
    }

    fn run(id: &str, status: Option<&str>, updated: &str, rev: i64) -> SubagentRun {
        SubagentRun {
            session_id: "cs".into(),
            native: claudette::model::SubagentRunUpdate {
                harness: "claude".into(),
                run_id: id.into(),
                status: status.map(str::to_string),
                tool_use_id: Some(format!("tool-{id}")),
                ..Default::default()
            },
            linked_session_id: None,
            report_kind: None,
            report_summary: None,
            updated_at: updated.into(),
            revision: rev,
        }
    }

    #[test]
    fn subagent_rollups_and_ordering() {
        let runs = vec![
            run("a", Some("completed"), "3", 1),
            run("b", Some("running"), "1", 1),
            run("c", Some("failed"), "2", 1),
            run("d", None, "4", 1),
        ];
        assert_eq!(
            rollup(&runs),
            Rollup {
                running: 2,
                done: 1,
                failed: 1
            }
        );
        let order: Vec<&str> = sorted_runs(&runs)
            .iter()
            .map(|r| r.native.run_id.as_str())
            .collect();
        assert_eq!(order, ["d", "b", "a", "c"]);
    }

    #[test]
    fn subagent_upserts_keep_the_newest_revision() {
        let mut ui = AgentUi::default();
        ui.upsert_subagent(run("a", Some("running"), "1", 2));
        ui.upsert_subagent(run("a", Some("completed"), "0", 1));
        assert_eq!(
            ui.subagents["cs"][0].native.status.as_deref(),
            Some("running")
        );
        ui.upsert_subagent(run("a", Some("completed"), "2", 3));
        assert_eq!(ui.subagents["cs"].len(), 1);
        assert_eq!(
            ui.subagents["cs"][0].native.status.as_deref(),
            Some("completed")
        );
        assert!(ui.run_for_tool("cs", "tool-a").is_some());
    }

    fn cmd(name: &str, desc: &str, aliases: &[&str]) -> SlashCommand {
        SlashCommand {
            name: name.into(),
            description: desc.into(),
            source: "builtin".into(),
            aliases: aliases.iter().map(|a| a.to_string()).collect(),
            argument_hint: None,
            kind: None,
        }
    }

    #[test]
    fn slash_filtering_ranks_prefix_then_substring_then_description() {
        let cmds = vec![
            cmd("compact", "Compact context", &[]),
            cmd("clear", "Fresh session", &["reset"]),
            cmd("add-dir", "More directories", &[]),
            cmd("review", "Review the branch", &[]),
            cmd("plugin", "Manage plugins", &["plugins"]),
        ];
        let names = |q: &str| -> Vec<String> {
            filter_slash(&cmds, q)
                .iter()
                .map(|c| c.name.clone())
                .collect()
        };
        assert_eq!(names("c"), ["clear", "compact"]);
        assert_eq!(names("res"), ["clear"]); // alias prefix
        assert_eq!(names("dir"), ["add-dir"]);
        assert_eq!(names("branch"), ["review"]);
        assert_eq!(names("").len(), 5);
        assert!(names("zzz").is_empty());
        assert_eq!(slash_query("/co"), Some("co"));
        assert_eq!(slash_query("/compact now"), None);
        assert_eq!(slash_query("hi /x"), None);
    }

    #[test]
    fn add_dir_parses_like_the_react_composer() {
        assert_eq!(parse_add_dir("/add-dir"), Some(Ok(DirOp::Pick)));
        assert_eq!(parse_add_dir("@add-dir ls"), Some(Ok(DirOp::List)));
        assert_eq!(parse_add_dir("/ADD-DIR clear"), Some(Ok(DirOp::Clear)));
        assert_eq!(
            parse_add_dir("/add-dir ~/src/a \"/tmp/b c\" d\\ e"),
            Some(Ok(DirOp::Add(vec![
                "~/src/a".into(),
                "/tmp/b c".into(),
                "d e".into()
            ])))
        );
        assert_eq!(
            parse_add_dir("/add-dir rm /x"),
            Some(Ok(DirOp::Remove(vec!["/x".into()])))
        );
        assert!(matches!(parse_add_dir("/add-dir remove"), Some(Err(_))));
        assert_eq!(parse_add_dir("/add-directory"), None);
        assert_eq!(parse_add_dir("please /add-dir x"), None);
        assert_eq!(short_dir("/Users/me/src/repo/"), "src/repo");
        assert_eq!(short_dir("/tmp"), "/tmp");
    }

    #[test]
    fn large_pastes_collapse_into_tokens_that_expand_on_send() {
        assert!(!should_collapse("short"));
        assert!(should_collapse(&"x".repeat(501)));
        assert!(should_collapse(&"l\n".repeat(9)));
        let long = PastedBlock::new(3, "l\n".repeat(12));
        assert_eq!(long.marker(), "[Pasted text #3 +11 lines]");
        let b = PastedBlock::new(1, "a\nb\nc".into());
        assert_eq!(b.marker(), "[Pasted text #1 · 5 chars]");
        let draft = format!("look at {} please", b.marker());
        assert_eq!(
            expand_pasted(&draft, std::slice::from_ref(&b)),
            "look at a\nb\nc please"
        );
        let mut blocks = vec![b.clone(), PastedBlock::new(2, "z".into())];
        prune_pasted(&draft, &mut blocks);
        assert_eq!(blocks, vec![b]);
    }

    #[test]
    fn queued_prompts_dispatch_fifo_when_idle() {
        let mut q = PromptQueue::default();
        let a = q.push("first".into(), TurnOptions::default(), Vec::new());
        let b = q.push("second".into(), TurnOptions::default(), Vec::new());
        let c = q.push("third".into(), TurnOptions::default(), Vec::new());
        assert!(q.next_ready(true, false).is_none());
        assert!(q.next_ready(false, true).is_none());
        assert_eq!(q.next_ready(false, false).unwrap().id, a);
        q.promote(c);
        assert_eq!(q.next_ready(false, false).unwrap().id, c);
        assert_eq!(q.remove(b).unwrap().text, "second");
        assert!(q.is_empty());
        assert!(q.next_ready(false, false).is_none());
    }
}
