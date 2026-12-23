//! What a subagent's card shows, from the call, its live card and the
//! session's run table.
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use claudette::agent::workflow_progress::is_terminal_task_status;
use egui::Ui;
use serde_json::Value;

use crate::chat_state::AgentUi;
use crate::chat_state::steps::{self, BINS, Step};
use crate::i18n::{t, tf};
use crate::ui::agent_status::AgentState;

/// `TaskState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskState {
    Progress,
    Done,
    Error,
    Stopped,
    Queued,
}

impl TaskState {
    /// The order a group counts them in (`ROLLUP_STATE_ORDER`).
    pub const ALL: [Self; 5] = [
        Self::Progress,
        Self::Done,
        Self::Error,
        Self::Stopped,
        Self::Queued,
    ];

    /// `taskStateGlyph`.
    pub fn glyph(self) -> AgentState {
        match self {
            Self::Progress => AgentState::Running,
            Self::Done => AgentState::Done,
            Self::Error => AgentState::Stopped,
            Self::Stopped => AgentState::Sleeping,
            Self::Queued => AgentState::Idle,
        }
    }

    pub fn word(self) -> &'static str {
        t(
            "chat",
            match self {
                Self::Progress => "task_state_progress",
                Self::Done => "task_state_done",
                Self::Error => "task_state_error",
                Self::Stopped => "task_state_stopped",
                Self::Queued => "task_state_queued",
            },
        )
    }

    pub fn count(self, count: usize) -> String {
        let key = match self {
            Self::Progress => "agents_running",
            Self::Done => "agents_done",
            Self::Error => "agents_failed",
            Self::Stopped => "agents_stopped",
            Self::Queued => "agents_queued",
        };
        tf("chat", key, &[("count", &count)])
    }
}

/// The call that launched the agent. `nested` and `thinking` are the saved
/// row's JSON, empty while the turn runs.
#[derive(Clone, Copy)]
pub struct Call<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub input: &'a str,
    pub result: Option<&'a str>,
    pub nested: &'a str,
    pub thinking: &'a str,
    pub live: bool,
}

/// Saved calls never change and live input only grows, so lengths tell
/// versions apart.
#[derive(Clone, Copy)]
struct Key<'a>(&'a Call<'a>);

impl Hash for Key<'_> {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let c = self.0;
        (c.id, c.input.len(), c.nested.len(), c.thinking.len()).hash(h);
    }
}

#[derive(Debug, Default)]
pub struct Input {
    description: Option<String>,
    pub kind: Option<String>,
    name: Option<String>,
    model: Option<String>,
    /// `agentPromptText`.
    pub prompt: String,
    background: bool,
}

impl Input {
    pub fn parse(json: &str) -> Self {
        let v = serde_json::from_str::<Value>(json).unwrap_or_default();
        let get = |key: &str| {
            let s = v[key].as_str().filter(|s| !s.trim().is_empty());
            s.map(str::to_owned)
        };
        Self {
            description: get("description"),
            kind: get("subagent_type"),
            name: get("name"),
            model: get("model").filter(|m| !m.eq_ignore_ascii_case("inherit")),
            prompt: get("prompt")
                .or_else(|| get("description"))
                .or_else(|| get("task"))
                .unwrap_or_default(),
            background: v["run_in_background"] == true,
        }
    }
}

#[derive(Default)]
struct Inputs;

impl egui::cache::ComputerMut<Key<'_>, Arc<Input>> for Inputs {
    fn compute(&mut self, Key(call): Key<'_>) -> Arc<Input> {
        Arc::new(Input::parse(call.input))
    }
}

pub fn input(ui: &Ui, call: &Call) -> Arc<Input> {
    ui.ctx().memory_mut(|m| {
        m.caches
            .cache::<egui::cache::FrameCache<Arc<Input>, Inputs>>()
            .get(Key(call))
            .clone()
    })
}

/// What a finished agent's row holds, read once its card is open.
#[derive(Clone, Default)]
pub struct Saved {
    steps: Arc<Vec<Arc<Step>>>,
    thinking: Arc<Vec<String>>,
}

impl Saved {
    pub fn steps<'a>(&'a self, d: &'a CardData) -> &'a [Arc<Step>] {
        if d.steps.is_empty() {
            &self.steps
        } else {
            d.steps
        }
    }

    pub fn thinking<'a>(&'a self, d: &'a CardData) -> &'a [String] {
        if d.thinking.is_empty() {
            &self.thinking
        } else {
            d.thinking
        }
    }
}

#[derive(Default)]
struct Reader;

impl egui::cache::ComputerMut<Key<'_>, Saved> for Reader {
    fn compute(&mut self, Key(call): Key<'_>) -> Saved {
        Saved {
            steps: Arc::new(Step::list(call.nested)),
            thinking: Arc::new(serde_json::from_str(call.thinking).unwrap_or_default()),
        }
    }
}

pub fn saved(ui: &Ui, call: &Call, d: &CardData) -> Saved {
    let known = !d.steps.is_empty() && !d.thinking.is_empty();
    if known || (call.nested.len() < 3 && call.thinking.len() < 3) {
        return Saved::default();
    }
    ui.ctx().memory_mut(|m| {
        m.caches
            .cache::<egui::cache::FrameCache<Saved, Reader>>()
            .get(Key(call))
            .clone()
    })
}

/// `deriveSubagentRow`.
pub struct CardData<'a> {
    pub title: String,
    pub state: TaskState,
    pub kind: Option<&'a str>,
    pub model: Option<&'a str>,
    pub source: Option<&'a str>,
    pub calls: Option<usize>,
    pub tokens: Option<i64>,
    /// Milliseconds.
    pub elapsed: Option<i64>,
    pub spark: Option<[u16; BINS]>,
    /// The latest call while running, by its step or only its tool.
    pub latest: Option<(Option<&'a Step>, &'a str)>,
    pub result: &'a str,
    /// How long a running agent has been silent.
    pub quiet: Option<String>,
    pub window: Option<i64>,
    pub prompt: &'a str,
    /// The id to stop it by, while it runs.
    pub task: Option<&'a str>,
    pub steps: &'a [Arc<Step>],
    pub thinking: &'a [String],
}

impl CardData<'_> {
    pub fn running(&self) -> bool {
        self.state == TaskState::Progress
    }

    /// The row's second line: the latest action, else the first line of the
    /// result (true).
    pub fn line(&self, root: Option<&str>) -> Option<(String, bool)> {
        if let Some((step, tool)) = self.latest {
            let action = step.map(|s| s.action(root));
            return Some((action.unwrap_or_else(|| tool.to_owned()), false));
        }
        let line = steps::result_line(self.result);
        (!self.running() && !line.is_empty()).then_some((line, true))
    }

    /// Which rule chose the model.
    pub fn why(&self) -> Option<String> {
        Some(match self.source? {
            "input" => t("chat", "agent_model_source_input").to_owned(),
            "definition" => match self.kind {
                Some(kind) => tf("chat", "agent_model_source_definition", &[("type", &kind)]),
                None => t("chat", "agent_model_source_definition_default").to_owned(),
            },
            "parent" => t("chat", "agent_model_source_parent").to_owned(),
            "provider" => t("chat", "agent_model_source_provider").to_owned(),
            _ => return None,
        })
    }
}

/// `agentTaskState` after `withHostAgentStatus`.
fn state(own: &str, host: Option<&str>, answered: bool, live: bool) -> TaskState {
    let own = own.to_ascii_lowercase();
    let host = host.map(str::to_ascii_lowercase);
    let status = match host.as_deref() {
        _ if is_terminal_task_status(&own) => own.as_str(),
        Some("disconnected") => "stopped",
        Some(host) if is_terminal_task_status(host) => host,
        _ => own.as_str(),
    };
    match status {
        "completed" => TaskState::Done,
        "failed" | "error" => TaskState::Error,
        s if is_terminal_task_status(s) => TaskState::Stopped,
        "running" | "starting" => TaskState::Progress,
        _ if answered => TaskState::Done,
        _ if live => TaskState::Progress,
        _ => TaskState::Queued,
    }
}

pub fn card_data<'a>(
    agents: &'a AgentUi,
    cs: &str,
    call: &Call<'a>,
    input: &'a Input,
) -> CardData<'a> {
    let run = agents.run_for_tool(cs, call.id).map(|r| (r, &r.native));
    let card = agents.card(cs, call.id);
    let meta = card.map(|c| &c.meta);
    let said = |s: &&str| !s.trim().is_empty();

    // A background launch's own result only says that it was launched.
    let returned = call.result.unwrap_or_default();
    let opening = returned
        .char_indices()
        .nth(64)
        .map_or(returned, |(i, _)| &returned[..i]);
    let launched = input.background || opening.contains("Async agent launched successfully");
    let result = meta
        .and_then(|m| m.agent_result_text.as_deref())
        .filter(said)
        .unwrap_or(if launched { "" } else { returned });

    let own = meta.and_then(|m| m.agent_status.as_deref());
    let host = run.and_then(|(_, n)| n.status.as_deref());
    let state = state(own.unwrap_or_default(), host, !result.is_empty(), call.live);
    let running = state == TaskState::Progress;
    let result = if result.is_empty() && !running {
        let summary = run.and_then(|(r, n)| r.report_summary.as_deref().or(n.summary.as_deref()));
        summary.unwrap_or_default()
    } else {
        result
    };

    let title = input
        .description
        .as_deref()
        .or_else(|| run.and_then(|(_, n)| n.assignment.as_deref()))
        .or_else(|| card.and_then(|c| c.description.as_deref()))
        .filter(said)
        .or(input.kind.as_deref())
        .or(input.name.as_deref())
        .unwrap_or(call.name);

    let reported = run.and_then(|(_, n)| n.model.as_deref());
    let observed = meta.and_then(|m| m.agent_model.as_deref());
    let source = if reported.is_some() {
        Some("provider")
    } else {
        let known = meta.and_then(|m| m.agent_model_source.as_deref());
        known.or(input.model.as_ref().map(|_| "input"))
    };
    let model = reported.or(observed).or(input.model.as_deref());
    let window = meta.and_then(|m| m.agent_context_window).or_else(|| {
        let known = agents.models();
        let model = known.iter().find(|m| Some(m.id.as_str()) == model)?;
        (model.context_tokens > 0).then_some(i64::from(model.context_tokens))
    });

    let now = chrono::Utc::now().timestamp_millis();
    let steps = card.map_or(&[][..], |c| &c.steps);
    let last = steps.last();
    let started = card.and_then(|c| c.started);
    let took = meta.and_then(|m| m.agent_duration_ms).filter(|ms| *ms > 0);
    let begun = started.or_else(|| steps.first()?.started);
    let heard = card
        .and_then(|c| c.seen)
        .max(last.and_then(|s| s.ended.max(s.started)));
    CardData {
        title: title.to_owned(),
        state,
        kind: input.kind.as_deref().filter(|k| *k != title),
        model,
        source,
        calls: meta
            .and_then(|m| usize::try_from(m.agent_tool_use_count?).ok())
            .or((!steps.is_empty()).then_some(steps.len())),
        tokens: meta.and_then(|m| m.agent_total_tokens),
        elapsed: match started.filter(|_| running) {
            Some(at) => took.max(Some(now - at)),
            None => took,
        },
        spark: begun
            .filter(|_| running && !steps.is_empty())
            .map(|at| steps::sparkline(steps, at, now.max(at + 1))),
        latest: running
            .then(|| match last {
                Some(step) => Some((Some(&**step), step.tool.as_str())),
                None => Some((None, card?.last_tool.as_deref()?)),
            })
            .flatten(),
        result,
        quiet: heard
            .filter(|_| running)
            .map(|at| steps::recency(now - at, true, false))
            .and_then(|(text, quiet)| quiet.then_some(text)),
        window,
        prompt: &input.prompt,
        task: card.and_then(|c| c.task.as_deref()).filter(|_| running),
        steps,
        thinking: card.map_or(&[][..], |c| &c.thinking),
    }
}
