//! Workflow and Agent cards survive both the end of the parent turn and
//! closing the window. The checkpoint writer and the process listener use
//! one lock per process so neither can miss a notification during INSERT.
mod nested;
mod receipts;
pub(crate) use receipts::Receipts;

use super::{Event, Worker, with_db};
use crate::chat_state::steps::Step;
use claudette::agent::workflow_progress::{
    REAPED_TASK_STATUS, is_terminal_task_status, reconcile_tree_on_terminal,
};
use claudette::agent::{
    AgentEvent, InnerStreamEvent, StartContentBlock, StreamEvent, WorkflowAgentProgress,
    WorkflowProgressEntry,
};
use claudette::db::AgentActivityUpdate;
use claudette::model::TurnToolActivity;
use std::sync::atomic::{AtomicBool, Ordering};
use std::{collections::HashMap, sync::Arc};

#[derive(Debug, Default, Clone)]
pub(crate) struct Card {
    pub meta: AgentActivityUpdate,
    pub description: Option<String>,
    pub last_tool: Option<String>,
    pub workflow: bool,
    pub phases: Vec<(i64, String)>,
    pub agents: Vec<WorkflowAgentProgress>,
    /// An agent's own task list calls, as saved JSON.
    pub nested: Arc<str>,
    /// Its id for the CLI, to stop it by.
    pub task: Option<String>,
    /// When it was launched and last heard from, in epoch milliseconds.
    /// Only known while the app has watched it.
    pub started: Option<i64>,
    pub seen: Option<i64>,
    /// Its tool calls and thinking so far. A finished agent from an earlier
    /// session has these in its saved row instead.
    pub steps: Arc<[Arc<Step>]>,
    pub thinking: Arc<[String]>,
}

fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn phases(tree: &[WorkflowProgressEntry]) -> Vec<(i64, String)> {
    tree.iter()
        .filter_map(|entry| match entry {
            WorkflowProgressEntry::Phase { index, title } if !title.trim().is_empty() => {
                Some((*index, title.clone()))
            }
            _ => None,
        })
        .collect()
}
impl Card {
    pub fn from_saved(tool: &TurnToolActivity) -> Self {
        let tree: Vec<WorkflowProgressEntry> =
            serde_json::from_str(&tool.workflow_progress_json).unwrap_or_default();
        Self {
            description: tool.agent_description.clone(),
            last_tool: tool.agent_last_tool_name.clone(),
            workflow: tool.tool_name == "Workflow",
            phases: phases(&tree),
            agents: super::latest_workflow_agents(&tree),
            task: tool.agent_task_id.clone(),
            meta: AgentActivityUpdate {
                agent_status: tool.agent_status.clone(),
                agent_result_text: tool.agent_result_text.clone(),
                agent_model: tool.agent_model.clone(),
                agent_model_source: tool.agent_model_source.clone(),
                agent_context_window: tool.agent_context_window,
                agent_duration_ms: tool.agent_duration_ms,
                agent_tool_use_count: tool.agent_tool_use_count,
                agent_total_tokens: tool.agent_total_tokens,
                ..Default::default()
            },
            ..Default::default()
        }
    }
    pub fn finished(&self) -> bool {
        self.meta
            .agent_status
            .as_deref()
            .is_some_and(is_terminal_task_status)
    }
}

#[derive(Default)]
struct Activity {
    saved: Option<(String, String)>,
    background: bool,
    card: Card,
    tree: Vec<WorkflowProgressEntry>,
    nested: nested::Nested,
}

impl Activity {
    fn in_flight(&self) -> bool {
        self.card.workflow
            || self.background
            || self.card.task.is_some()
            || self.card.meta.agent_status.is_some()
    }

    /// Outlives its turn and has not reported back.
    fn working(&self) -> bool {
        (self.card.workflow || self.background) && !self.card.finished()
    }

    fn update(&mut self, event: StreamEvent) {
        let StreamEvent::System {
            task_id,
            description,
            last_tool_name,
            summary,
            workflow_progress,
            status,
            usage,
            ..
        } = event
        else {
            return;
        };
        if let Some(id) = task_id {
            self.card.task = Some(id);
        }
        let card = &mut self.card;
        card.seen = Some(now());
        if description.is_some() {
            card.description = description;
        }
        if last_tool_name.is_some() {
            card.last_tool = last_tool_name;
        }
        if !card.finished() {
            card.meta.agent_status = Some(status.unwrap_or_else(|| "running".into()));
        }
        if summary.is_some() && !self.nested.reported {
            card.meta.agent_result_text = summary;
        }
        if let Some(usage) = usage {
            let meta = &mut card.meta;
            if let Some(count) = usage.tool_uses {
                meta.agent_tool_use_count = count.try_into().ok();
            }
            if let Some(count) = usage.total_tokens {
                meta.agent_total_tokens = count.try_into().ok();
            }
            if let Some(ms) = usage.duration_ms {
                meta.agent_duration_ms = ms.try_into().ok();
            }
        }
        if let Some(tree) = workflow_progress {
            self.tree = tree;
            self.card.workflow = true;
        }
        self.reconcile();
    }

    fn reconcile(&mut self) {
        if let Some(status) = self.card.meta.agent_status.as_deref() {
            reconcile_tree_on_terminal(&mut self.tree, status);
        }
        self.card.phases = phases(&self.tree);
        self.card.agents = super::latest_workflow_agents(&self.tree);
    }

    fn fill(&self, tool: &mut TurnToolActivity) {
        let fields = &self.card.meta;
        tool.agent_task_id = self.card.task.clone();
        tool.agent_last_tool_name = self.card.last_tool.clone();
        tool.agent_description = self.card.description.clone();
        tool.agent_status = fields.agent_status.clone();
        tool.agent_result_text = fields.agent_result_text.clone();
        tool.agent_total_tokens = fields.agent_total_tokens;
        tool.agent_tool_use_count = fields.agent_tool_use_count;
        tool.agent_duration_ms = fields.agent_duration_ms;
        tool.agent_model = fields.agent_model.clone();
        tool.agent_model_source = fields.agent_model_source.clone();
        tool.agent_context_window = fields.agent_context_window;
        if let Some(calls) = self.nested.calls_json() {
            tool.agent_tool_calls_json = calls;
        }
        if let Some(blocks) = self.nested.thinking_json() {
            tool.agent_thinking_blocks_json = blocks;
        }
        if !self.tree.is_empty()
            && let Ok(tree) = serde_json::to_string(&self.tree)
        {
            tool.workflow_progress_json = tree;
        }
    }
}

/// Only copy events with useful task data, never the transcript deltas.
pub(crate) enum Signal {
    Begin(String, bool),
    Receipt(String, Option<String>, bool),
    Notification(claudette::agent::background::TaskNotification),
    Model(Option<String>, String),
    Windows(Vec<(String, i64)>),
    Tick(Box<StreamEvent>),
    /// A Claude Code hook's input.
    Hook(serde_json::Value),
}

impl Signal {
    pub(crate) fn capture(event: &AgentEvent) -> Option<Self> {
        let AgentEvent::Stream(stream) = event else {
            return None;
        };
        match stream {
            StreamEvent::Stream {
                event:
                    InnerStreamEvent::ContentBlockStart {
                        content_block: Some(StartContentBlock::ToolUse { id, name, .. }),
                        ..
                    },
            } if matches!(name.as_str(), "Workflow" | "Agent" | "Task") => {
                Some(Self::Begin(id.clone(), name == "Workflow"))
            }
            StreamEvent::System { subtype, .. }
                if matches!(
                    subtype.as_str(),
                    "task_started" | "task_progress" | "task_notification"
                ) =>
            {
                Some(Self::Tick(Box::new(stream.clone())))
            }
            StreamEvent::Assistant {
                message,
                parent_tool_use_id,
            } => message
                .model
                .as_ref()
                .map(|m| Self::Model(parent_tool_use_id.clone(), m.clone())),
            StreamEvent::Result {
                model_usage: Some(usage),
                ..
            } => Some(Self::Windows(
                usage
                    .iter()
                    .filter_map(|(name, u)| {
                        Some((name.clone(), i64::try_from(u.context_window?).ok()?))
                    })
                    .collect(),
            )),
            _ => None,
        }
    }
}

#[derive(Default)]
struct State {
    parent_model: Option<String>,
    windows: HashMap<String, i64>,
    activities: HashMap<String, Activity>,
    pending: nested::Pending,
}

#[derive(Default, Clone)]
pub(crate) struct Store(Arc<tokio::sync::Mutex<State>>, Arc<AtomicBool>);

fn notify(w: &Worker, cs: &str, id: &str, card: &Card) {
    w.emitter.emit(Event::TaskCard {
        chat_session_id: cs.to_owned(),
        tool_use_id: id.to_owned(),
        card: Box::new(card.clone()),
    });
}

pub(crate) fn model_family(s: &str) -> Option<&'static str> {
    ["haiku", "sonnet", "opus", "fable"]
        .into_iter()
        .find(|name| {
            s.trim()
                .split(['-', '['])
                .any(|part| part.eq_ignore_ascii_case(name))
        })
}

fn same_family(left: &str, right: &str) -> bool {
    left.trim().eq_ignore_ascii_case(right.trim())
        || model_family(left).is_some_and(|a| Some(a) == model_family(right))
}

fn observed(meta: &mut AgentActivityUpdate, model: String, parent: Option<&str>) {
    if matches!(meta.agent_model_source.as_deref(), Some("parent") | None) {
        let different = parent
            .or(meta.agent_model.as_deref())
            .is_some_and(|m| !same_family(m, &model));
        meta.agent_model_source = Some(if different { "definition" } else { "parent" }.into());
    }
    meta.agent_model = Some(model);
}

fn resolve(
    tool: &mut TurnToolActivity,
    worktree: &str,
    parent: Option<&str>,
    windows: &HashMap<String, i64>,
) {
    if !matches!(tool.tool_name.as_str(), "Agent" | "Task") {
        return;
    }
    let input = serde_json::from_str::<serde_json::Value>(&tool.input_json).unwrap_or_default();
    let declared = input.get("model").and_then(|v| v.as_str());
    let kind = input.get("subagent_type").and_then(|v| v.as_str());
    let mut result = AgentActivityUpdate::default();
    if let Some(resolved) = claudette::agent::subagent_model::resolve_for_worktree(
        Some(std::path::Path::new(worktree)),
        kind,
        declared,
        parent,
    ) {
        use claudette::agent::subagent_model::SubagentModelSource::*;
        result.agent_model_source = Some(
            match resolved.source {
                Input => "input",
                Definition => "definition",
                Parent => "parent",
                Provider => "provider",
            }
            .into(),
        );
        result.agent_model = Some(resolved.model);
    }
    if let Some(model) = tool.agent_model.take() {
        observed(&mut result, model, parent);
    }
    tool.agent_model_source = result.agent_model_source;
    tool.agent_model = result.agent_model;
    tool.agent_context_window = tool
        .agent_model
        .as_ref()
        .and_then(|m| windows.get(m))
        .copied()
        .or(tool.agent_context_window);
}

fn identify(
    activities: &HashMap<String, Activity>,
    tool: Option<&str>,
    task: Option<&str>,
) -> Option<String> {
    if let Some(id) = tool
        && let Some(a) = activities.get(id)
        && (task.is_none() || a.card.task.is_none() || a.card.task.as_deref() == task)
    {
        return Some(id.to_string());
    }
    let task = task?;
    activities
        .iter()
        .find(|(_, a)| a.card.task.as_deref() == Some(task))
        .map(|(id, _)| id.clone())
}
impl Store {
    /// A background agent or workflow is running. Never waits, so it is safe
    /// to ask while holding the session map.
    pub(crate) fn busy(&self) -> bool {
        self.1.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    pub(super) fn set_busy_for_test(&self, busy: bool) {
        self.1.store(busy, Ordering::Relaxed);
    }

    fn note_busy(&self, state: &State) {
        let busy = state.activities.values().any(Activity::working);
        self.1.store(busy, Ordering::Relaxed);
    }

    pub(crate) async fn observe(&self, w: &Worker, cs: &str, generation: i64, signal: Signal) {
        if let Signal::Hook(input) = signal {
            self.hook(w, cs, generation, input).await;
        } else {
            self.apply(w, cs, generation, signal).await;
        }
        let mut state = self.0.lock().await;
        for id in state.adopt() {
            if let Some(activity) = state.activities.get(&id) {
                notify(w, cs, &id, &activity.card);
            }
        }
        self.note_busy(&state);
    }

    async fn hook(&self, w: &Worker, cs: &str, generation: i64, input: serde_json::Value) {
        let mut state = self.0.lock().await;
        match state.hook(&input) {
            Some(nested::Change::Call(id)) => {
                if let Some(activity) = state.activities.get(&id) {
                    notify(w, cs, &id, &activity.card);
                }
            }
            // Kept: the notification still brings the totals.
            Some(nested::Change::Stopped(id)) => {
                if let Some(activity) = state.activities.get_mut(&id) {
                    publish(w, cs, generation, &id, activity).await;
                    if activity.saved.is_some() {
                        activity.nested.clear();
                    }
                }
            }
            None => {}
        }
    }

    async fn apply(&self, w: &Worker, cs: &str, generation: i64, signal: Signal) {
        let mut state = self.0.lock().await;
        let State {
            activities,
            parent_model,
            windows,
            ..
        } = &mut *state;
        let (id, activity) = match signal {
            Signal::Begin(id, workflow) => {
                let activity = activities.entry(id.clone()).or_default();
                activity.card.workflow = workflow;
                let first = activity.card.started.is_none();
                if first {
                    activity.card.started = Some(now());
                }
                if workflow && activity.card.meta.agent_status.is_none() {
                    activity.card.meta.agent_status = Some("running".into());
                    notify(w, cs, &id, &activity.card);
                } else if first {
                    notify(w, cs, &id, &activity.card);
                }
                return;
            }
            Signal::Model(None, model) => {
                *parent_model = Some(model);
                return;
            }
            Signal::Model(Some(id), model) => {
                let Some(activity) = activities.get_mut(&id) else {
                    return;
                };
                activity.card.meta.agent_context_window = windows.get(&model).copied();
                observed(&mut activity.card.meta, model, parent_model.as_deref());
                (id, activity)
            }
            Signal::Windows(updated) => {
                if updated.is_empty() {
                    return;
                }
                windows.extend(updated);
                for (id, activity) in activities {
                    let meta = &mut activity.card.meta;
                    if let Some(window) = meta.agent_model.as_ref().and_then(|m| windows.get(m))
                        && meta.agent_context_window != Some(*window)
                    {
                        meta.agent_context_window = Some(*window);
                        publish(w, cs, generation, id, activity).await;
                    }
                }
                return;
            }
            Signal::Receipt(id, task, error) => {
                let Some(activity) = activities.get_mut(&id) else {
                    return;
                };
                if !activity.card.workflow || activity.card.finished() {
                    return;
                }
                if let Some(task) = task {
                    activity.card.task = Some(task);
                }
                if error || activity.card.task.is_none() {
                    activity.card.meta.agent_status =
                        Some(if error { "failed" } else { "completed" }.into());
                    activity.reconcile();
                }
                (id, activity)
            }
            Signal::Notification(n) => {
                let Some(id) = identify(activities, n.tool_use_id.as_deref(), Some(&n.task_id))
                else {
                    return;
                };
                let Some(activity) = activities.get_mut(&id) else {
                    return;
                };
                if activity.card.finished() {
                    return;
                }
                activity.card.task = Some(n.task_id);
                activity.card.meta.agent_status = n.status;
                if n.summary.is_some() {
                    activity.card.meta.agent_result_text = n.summary;
                }
                activity.reconcile();
                (id, activity)
            }
            Signal::Hook(_) => return,
            Signal::Tick(tick) => {
                let StreamEvent::System {
                    tool_use_id,
                    task_id,
                    ..
                } = &*tick
                else {
                    return;
                };
                let Some(id) = identify(activities, tool_use_id.as_deref(), task_id.as_deref())
                else {
                    return;
                };
                let Some(activity) = activities.get_mut(&id) else {
                    return;
                };
                activity.update(*tick);
                (id, activity)
            }
        };
        let done = activity.card.finished() && activity.saved.is_some();
        publish(w, cs, generation, &id, activity).await;
        if done {
            activities.remove(&id);
        }
    }

    pub(crate) async fn close(&self, w: &Worker, cs: &str, generation: i64) {
        let mut state = self.0.lock().await;
        for (id, activity) in &mut state.activities {
            if activity.in_flight() && !activity.card.finished() {
                activity.card.meta.agent_status = Some(REAPED_TASK_STATUS.into());
                activity.reconcile();
                publish(w, cs, generation, id, activity).await;
            }
        }
        self.note_busy(&state);
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn save(
        &self,
        w: &Worker,
        cs: &str,
        checkpoint: String,
        count: i32,
        mut tools: Vec<TurnToolActivity>,
        worktree: String,
        parent: Option<String>,
    ) -> Result<(), String> {
        let mut state = self.0.lock().await;
        let parent = state.parent_model.clone().or(parent);
        let windows = state.windows.clone();
        for tool in &mut tools {
            tool.checkpoint_id = checkpoint.clone();
            if let Some(activity) = state.activities.get(&tool.tool_use_id) {
                activity.fill(tool);
            }
        }
        let saved = with_db(w, move |db| {
            for tool in &mut tools {
                resolve(tool, &worktree, parent.as_deref(), &windows);
            }
            db.save_turn_tool_activities(&checkpoint, count, &tools)
                .map_err(|e| e.to_string())?;
            Ok(tools)
        })
        .await?;
        // Keep one turn of grace for a delayed first notification. Ordinary
        // synchronous worker calls must not accumulate in a long-lived CLI.
        state
            .activities
            .retain(|_, a| a.saved.is_none() || (a.in_flight() && !a.card.finished()));
        for tool in saved {
            if !matches!(tool.tool_name.as_str(), "Agent" | "Task" | "Workflow") {
                continue;
            }
            let id = tool.tool_use_id;
            let activity = state.activities.entry(id.clone()).or_default();
            activity.card.workflow = tool.tool_name == "Workflow";
            activity.saved = Some((tool.checkpoint_id, tool.id));
            activity.background = serde_json::from_str::<serde_json::Value>(&tool.input_json)
                .ok()
                .is_some_and(|v| v["run_in_background"] == true);
            activity.card.meta.agent_model = tool.agent_model;
            activity.card.meta.agent_model_source = tool.agent_model_source;
            activity.card.meta.agent_context_window = tool.agent_context_window;
            notify(w, cs, &id, &activity.card);
            if activity.card.finished() {
                state.activities.remove(&id);
            }
        }
        self.note_busy(&state);
        Ok(())
    }
}

async fn publish(w: &Worker, cs: &str, generation: i64, id: &str, activity: &Activity) {
    if let Some((checkpoint, row)) = activity.saved.clone() {
        let chat = cs.to_owned();
        let mut meta = activity.card.meta.clone();
        // Whole files can be in there, so only once.
        if activity.card.finished() {
            meta.agent_tool_calls_json = activity.nested.calls_json();
            meta.agent_thinking_blocks_json = activity.nested.thinking_json();
        }
        let description = activity.card.description.clone();
        let last_tool = activity.card.last_tool.clone();
        let task = activity.card.task.clone();
        let tree = activity.tree.clone();
        let saved = with_db(w, move |db| {
            // Always finish the exact saved row, even if a new process
            // has taken over. Only the current generation can update live UI.
            let n = db
                .update_worker_progress(
                    &checkpoint,
                    &row,
                    claudette::db::WorkerProgress {
                        task_id: task.as_deref(),
                        description: description.as_deref(),
                        last_tool: last_tool.as_deref(),
                        tree: &tree,
                        meta: &meta,
                    },
                )
                .map_err(|e| e.to_string())?;
            Ok(n > 0 && db.subagent_generation(&chat).map_err(|e| e.to_string())? == generation)
        })
        .await;
        match saved {
            Ok(false) => return,
            Err(e) => {
                tracing::warn!(target:"claudette::egui",error=%e,"could not persist worker progress")
            }
            Ok(true) => {}
        }
    }
    notify(w, cs, id, &activity.card);
    if activity.card.workflow && activity.card.finished() && crate::backend::remote::bus::is_open()
    {
        let workspace = w
            .runtime
            .sessions
            .lock()
            .await
            .get(cs)
            .filter(|l| l.generation == generation)
            .map(|l| l.workspace_id.clone());
        if let Some(workspace_id) = workspace {
            let event = claudette::agent::workflow_progress::WorkflowActivityStatusEvent {
                workspace_id,
                chat_session_id: cs.to_owned(),
                tool_use_id: id.to_owned(),
                status: activity.card.meta.agent_status.clone().unwrap_or_default(),
                workflow_progress: (!activity.tree.is_empty()).then(|| activity.tree.clone()),
            };
            if let Ok(payload) = serde_json::to_value(event) {
                crate::backend::remote::bus::publish("workflow-activity-status", payload);
            }
        }
    }
}

/// On a history refresh, only the exclusive instance may close orphaned
/// workflows. In particular a persistent *idle* agent can own live work.
pub(crate) async fn sweep(w: &Worker, cs: &str, exclusive: bool) -> Result<usize, String> {
    if !exclusive {
        return Ok(0);
    }
    let sessions = w.runtime.sessions.lock().await;
    if sessions.contains_key(cs) || w.running.lock().map_or(true, |live| live.contains_key(cs)) {
        return Ok(0);
    }
    let session = cs.to_owned();
    let resolved = with_db(w, move |db| {
        db.resolve_orphaned_workflow_activities_for_session(&session)
            .map_err(|e| e.to_string())
    })
    .await?;
    drop(sessions);
    Ok(resolved)
}

#[cfg(test)]
mod tests;
