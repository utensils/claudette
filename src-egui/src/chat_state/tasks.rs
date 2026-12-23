//! Task lists read back out of the agent's own tool calls, without any UI:
//! the task tracker (the list, its replaced runs, the running count per
//! turn) and the subagent merge (each subagent's list joined to its
//! durable run row). `TaskCreate` / `TaskUpdate` / `TaskStop` edit one list;
//! `TodoWrite`, `update_steps` and `update_plan` replace theirs whole.

use std::collections::HashSet;

use claudette::model::{CompletedTurnData, SubagentRun};
use serde_json::Value;

use crate::backend::turn::progress::Card;
use crate::i18n::{t, tf};
use crate::state::ToolCall;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Pending,
    InProgress,
    Completed,
    Blocked,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Task {
    pub id: String,
    pub text: String,
    pub status: Status,
    /// `Some(true)`: high, `Some(false)`: low. Medium has no badge.
    pub high: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct List {
    pub tasks: Vec<Task>,
    pub note: Option<String>,
}

impl List {
    pub fn done(&self) -> usize {
        self.tasks
            .iter()
            .filter(|t| t.status == Status::Completed)
            .count()
    }

    /// The row to keep in view: in progress, else pending, else the last.
    pub fn active(&self) -> Option<usize> {
        let find = |s| self.tasks.iter().position(|t| t.status == s);
        find(Status::InProgress)
            .or_else(|| find(Status::Pending))
            .or(self.tasks.len().checked_sub(1))
    }
}

/// `AgentDetails` plus what the pane shows about the launching call.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Agent {
    pub status: String,
    pub native: Option<String>,
    pub harness: Option<String>,
    pub summary: Option<String>,
    pub report: Option<(String, String)>,
    pub updated: Option<String>,
    pub parent: Option<String>,
    pub linked: Option<String>,
    pub tool: Option<String>,
    pub model: Option<String>,
    /// `subagent_type` of the launching call.
    pub kind: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Run {
    pub id: String,
    pub seq: usize,
    pub label: Option<String>,
    pub tip: Option<String>,
    pub list: List,
    pub agent: Option<Agent>,
}

impl Run {
    pub fn weight(&self) -> usize {
        let n = self.list.tasks.len();
        if self.agent.is_some() { n.max(1) } else { n }
    }

    pub fn title(&self) -> String {
        self.label
            .clone()
            .unwrap_or_else(|| tf("common", "tasks_run_n", &[("sequence", &self.seq)]))
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Tracked {
    pub current: List,
    pub history: Vec<Run>,
    pub agents: Vec<Run>,
    /// Everything launched alongside an agent still running, finished ones
    /// too, then any other running agent (`agentPaneItems`).
    pub group: Vec<Run>,
}

impl Tracked {
    /// `lanes`: tool call ids per turn, the live turn first, then newest.
    pub fn gather<'a>(&mut self, mut lanes: impl Iterator<Item = Vec<&'a str>>) {
        fn tool(r: &Run) -> Option<&str> {
            r.agent.as_ref()?.tool.as_deref()
        }
        if self.agents.is_empty() {
            return;
        }
        let lane = lanes
            .find(|ids| {
                self.agents
                    .iter()
                    .any(|r| tool(r).is_some_and(|t| ids.contains(&t)))
            })
            .unwrap_or_default();
        let mut group: Vec<Run> = Vec::new();
        for id in &lane {
            let known = self.agents.iter().chain(&self.history);
            group.extend(known.filter(|r| tool(r) == Some(id)).cloned());
        }
        let rest = self
            .agents
            .iter()
            .filter(|r| !group.iter().any(|g| g.id == r.id));
        let rest = rest.cloned().collect::<Vec<_>>();
        group.extend(rest);
        self.group = group;
    }

    pub fn weight(&self) -> usize {
        self.current.tasks.len() + self.agents.iter().map(Run::weight).sum::<usize>()
    }
}

pub fn is_live(status: &str) -> bool {
    matches!(
        status.to_ascii_lowercase().as_str(),
        "running" | "starting" | "delegated" | "needs_approval"
    )
}

fn text(v: &Value, key: &str) -> Option<String> {
    let s = v.get(key)?.as_str()?.trim();
    (!s.is_empty()).then(|| s.to_owned())
}

/// A tool call, saved or live.
pub struct Call<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub input: &'a str,
    pub result: &'a str,
    pub task: Option<&'a str>,
    pub about: Option<&'a str>,
    pub status: Option<&'a str>,
    pub outcome: Option<&'a str>,
    /// The agent's own calls, as saved JSON.
    pub nested: &'a str,
    pub saved: bool,
}

impl<'a> Call<'a> {
    pub fn saved(turn: &'a CompletedTurnData) -> impl Iterator<Item = Self> {
        turn.activities.iter().map(|a| Self {
            id: &a.tool_use_id,
            name: &a.tool_name,
            input: &a.input_json,
            result: &a.result_text,
            task: a.agent_task_id.as_deref(),
            about: a.agent_description.as_deref(),
            status: a.agent_status.as_deref(),
            outcome: a.agent_result_text.as_deref(),
            nested: &a.agent_tool_calls_json,
            saved: true,
        })
    }

    pub fn live(c: &'a ToolCall, card: Option<&'a Card>) -> Self {
        let meta = card.map(|c| &c.meta);
        Self {
            id: &c.id,
            name: &c.name,
            input: &c.input,
            result: c.result.as_deref().unwrap_or_default(),
            task: None,
            about: card.and_then(|c| c.description.as_deref()),
            status: meta.and_then(|m| m.agent_status.as_deref()),
            outcome: meta.and_then(|m| m.agent_result_text.as_deref()),
            nested: card.map_or("", |c| &c.nested),
            saved: false,
        }
    }

    fn agent(&self) -> bool {
        matches!(self.name, "Agent" | "Task")
    }
}

/// `normalizeStatus`: snake, camel and spaced spellings.
fn status(raw: Option<&str>) -> Status {
    let key: String = raw
        .unwrap_or_default()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect();
    match key.as_str() {
        "completed" | "done" => Status::Completed,
        "inprogress" | "started" | "running" => Status::InProgress,
        "blocked" => Status::Blocked,
        "cancelled" | "canceled" | "stopped" | "deleted" => Status::Cancelled,
        _ => Status::Pending,
    }
}

fn priority(v: &Value) -> Option<bool> {
    match text(v, "priority")?.to_ascii_lowercase().as_str() {
        "high" | "h" => Some(true),
        "low" | "l" => Some(false),
        _ => None,
    }
}

fn scalar(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// `extractTaskId`: JSON `task_id` / `id`, else "task #3" or "id: 3".
fn created_id(result: &str) -> Option<String> {
    if let Ok(v) = serde_json::from_str::<Value>(result)
        && let Some(id) = v.get("task_id").or_else(|| v.get("id")).and_then(scalar)
    {
        return Some(id);
    }
    let lower = result.to_ascii_lowercase();
    let after = |word: &str, sep: fn(char) -> bool, need: bool| {
        lower.match_indices(word).find_map(|(i, _)| {
            let rest = &lower[i + word.len()..];
            let tail = rest.trim_start_matches(sep);
            let n = tail
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(tail.len());
            (n > 0 && (!need || tail.len() < rest.len())).then(|| (i, tail[..n].to_owned()))
        })
    };
    let task = after("task", |c| c.is_whitespace() || c == '#', false);
    let id = after("id", |c| c.is_whitespace() || c == ':', true);
    task.into_iter().chain(id).min().map(|(_, id)| id)
}

/// The brief title, else the body.
fn title(v: &Value) -> String {
    text(v, "subject")
        .or_else(|| Some(v.get("description")?.as_str()?.to_owned()))
        .unwrap_or_default()
}

fn target(v: &Value) -> Option<String> {
    ["taskId", "task_id", "shell_id"]
        .iter()
        .find_map(|k| scalar(v.get(k)?))
        .filter(|id| !id.is_empty())
}

#[derive(Default)]
struct Lists {
    tasks: Vec<Task>,
    todos: Vec<Task>,
    plan: Vec<Task>,
    note: Option<String>,
    next: usize,
}

impl Lists {
    fn fresh(&mut self, prefix: &str) -> String {
        self.next += 1;
        format!("_{prefix}{}", self.next)
    }

    fn put(&mut self, task: Task) {
        match self.tasks.iter_mut().find(|t| t.id == task.id) {
            Some(slot) => *slot = task,
            None => self.tasks.push(task),
        }
    }

    fn create(&mut self, v: &Value, id: Option<String>) {
        let id = id.unwrap_or_else(|| self.fresh("t"));
        self.put(Task {
            id,
            text: title(v),
            status: status(v["status"].as_str()),
            high: priority(v),
        });
    }

    fn update(&mut self, v: &Value) {
        let Some(id) = target(v) else { return };
        let raw = v["status"].as_str();
        if let Some(task) = self.tasks.iter_mut().find(|t| t.id == id) {
            if raw.is_some() {
                task.status = status(raw);
            }
            // The description of an update is the long body, not the title.
            if let Some(subject) = text(v, "subject") {
                task.text = subject;
            }
            if v.get("priority").is_some() {
                task.high = priority(v);
            }
        } else {
            let text = match title(v) {
                s if s.is_empty() => tf("modals", "task_default_description", &[("id", &id)]),
                s => s,
            };
            self.put(Task {
                id,
                text,
                status: status(raw),
                high: priority(v),
            });
        }
    }

    /// Replace the to-do or plan list. False when the input has no list.
    fn replace(&mut self, name: &str, v: &Value) -> bool {
        let (key, field, prefix) = match name {
            "TodoWrite" => ("todos", "content", "d"),
            "update_steps" => ("steps", "title", "s"),
            _ => ("plan", "step", "p"),
        };
        let Some(rows) = v[key].as_array() else {
            return false;
        };
        let mut list: Vec<Task> = Vec::with_capacity(rows.len());
        for row in rows.iter().filter(|r| r.is_object()) {
            let mut what = row[field].as_str().unwrap_or_default();
            let mut state = status(row["status"].as_str());
            if name == "update_steps" {
                if what.is_empty() {
                    what = row["content"].as_str().unwrap_or_default();
                }
                if what.trim().is_empty() {
                    continue;
                }
                if matches!(row["status"].as_str(), Some("skipped" | "failed")) {
                    state = Status::Cancelled;
                }
            }
            // A plan has one step in progress at a time.
            if name == "update_plan"
                && state == Status::InProgress
                && list.iter().any(|t| t.status == state)
            {
                state = Status::Pending;
            }
            let id = (name == "TodoWrite").then(|| scalar(&row["id"])).flatten();
            let id = id.unwrap_or_else(|| self.fresh(prefix));
            list.push(Task {
                id,
                text: what.to_owned(),
                status: state,
                high: (name == "TodoWrite").then(|| priority(row)).flatten(),
            });
        }
        if name == "update_plan" {
            self.note = text(v, "explanation").filter(|_| !list.is_empty());
            self.plan = list;
        } else {
            self.todos = list;
        }
        true
    }

    fn finish(self) -> List {
        let mut tasks = self.tasks;
        tasks.extend(self.todos);
        tasks.extend(self.plan);
        List {
            note: self.note.filter(|_| !tasks.is_empty()),
            tasks,
        }
    }
}

/// `isReplacedTodoRun`: the new list shares too little with the old one.
fn replaced(old: &[Task], new: &[Task]) -> bool {
    let set = |v: &[Task]| -> HashSet<String> {
        v.iter()
            .map(|t| {
                let words = t.text.split_whitespace().collect::<Vec<_>>();
                words.join(" ").to_lowercase()
            })
            .filter(|s| !s.is_empty())
            .collect()
    };
    let (a, b) = (set(old), set(new));
    if a.is_empty() || b.is_empty() {
        return false;
    }
    let shared = a.intersection(&b).count();
    if a.len().min(b.len()) <= 1 {
        return shared == 0;
    }
    (shared as f32) < 0.25 * (a.len() + b.len() - shared) as f32
}

/// The label (first line, 80 characters) and, when cut, the whole text.
fn label(call: &Call) -> (String, Option<String>) {
    let raw = call.about.unwrap_or_default().trim();
    let Some(first) = raw.lines().map(str::trim).find(|l| !l.is_empty()) else {
        let name = if call.name.is_empty() {
            let id: String = call.id.chars().take(8).collect();
            tf("modals", "subagent_default_label", &[("id", &id)])
        } else {
            call.name.to_owned()
        };
        return (name, None);
    };
    let squash = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut short = squash(first);
    if short.chars().count() > 80 {
        let cut: String = short.chars().take(79).collect();
        short = format!("{}…", cut.trim_end());
    }
    let full = squash(raw);
    let tip = (full != short).then_some(full);
    (short, tip)
}

fn agent_run(call: &Call) -> Run {
    let mut lists = Lists::default();
    let nested: Vec<Value> = serde_json::from_str(call.nested).unwrap_or_default();
    for c in &nested {
        let name = c["toolName"].as_str().unwrap_or_default();
        // The input is already an object, and a created task's id is in
        // the response.
        let v = &c["input"];
        if !v.is_object() {
            continue;
        }
        match name {
            "TaskCreate" => lists.create(v, scalar(&c["response"]["task"]["id"])),
            "TaskUpdate" if deleted(v) => {
                let id = target(v);
                lists.tasks.retain(|t| Some(&t.id) != id.as_ref());
            }
            "TaskUpdate" => lists.update(v),
            "TaskStop" => {
                let id = target(v);
                for t in lists
                    .tasks
                    .iter_mut()
                    .filter(|t| Some(&t.id) == id.as_ref())
                {
                    t.status = Status::Cancelled;
                }
            }
            "TodoWrite" | "update_steps" | "update_plan" => {
                lists.replace(name, v);
            }
            _ => {}
        }
    }
    let (label, tip) = label(call);
    let status = call.status.map(str::to_lowercase).unwrap_or_else(|| {
        let known = if call.outcome.is_some_and(|s| !s.is_empty()) {
            "completed"
        } else if call.saved {
            "unknown"
        } else {
            "delegated"
        };
        known.to_owned()
    });
    let input: Value = serde_json::from_str(call.input).unwrap_or_default();
    Run {
        id: call.id.to_owned(),
        seq: 0,
        label: Some(label),
        tip,
        list: lists.finish(),
        agent: Some(Agent {
            status,
            native: call.task.map(str::to_owned),
            summary: call.outcome.map(str::to_owned),
            tool: Some(call.id.to_owned()),
            kind: text(&input, "subagent_type"),
            ..Default::default()
        }),
    }
}

fn deleted(v: &Value) -> bool {
    v["status"]
        .as_str()
        .is_some_and(|s| s.eq_ignore_ascii_case("deleted"))
}

#[derive(Default)]
struct Archive {
    history: Vec<Run>,
    seq: usize,
}

impl Archive {
    fn next(&mut self) -> usize {
        self.seq += 1;
        self.seq
    }

    fn push(&mut self, kind: &str, seq: usize, tasks: Vec<Task>, note: Option<String>) {
        self.history.push(Run {
            id: format!("{kind}-run-{seq}"),
            seq,
            list: List { tasks, note },
            ..Default::default()
        });
    }

    /// Deleting every task and creating again is a new list, so the old one
    /// is archived. A partial clear only refines the current one.
    fn cleared(&mut self, lists: &mut Lists, gone: &mut Vec<Task>) {
        if gone.is_empty() {
            return;
        }
        let mut run = std::mem::take(gone);
        if lists.tasks.iter().any(|t| t.status != Status::Cancelled) {
            return;
        }
        for t in lists.tasks.drain(..) {
            if !run.iter().any(|r| r.id == t.id) {
                run.push(t);
            }
        }
        let seq = self.next();
        self.push("task", seq, run, None);
    }
}

/// The tools whose calls edit a list.
pub fn is_task_tool(name: &str) -> bool {
    matches!(
        name,
        "TaskCreate" | "TaskUpdate" | "TaskStop" | "TodoWrite" | "update_plan" | "update_steps"
    )
}

/// `hasTaskActivity` / `turnHasTaskActivity`, over the calls' tool names.
pub fn has_task_activity<'a>(names: impl IntoIterator<Item = &'a str>) -> bool {
    names.into_iter().any(is_task_tool)
}

impl Lists {
    /// `processActivities`: edits only, no archive of replaced lists.
    fn apply(&mut self, call: &Call) {
        if !is_task_tool(call.name) {
            return;
        }
        let Ok(v) = serde_json::from_str::<Value>(call.input) else {
            return;
        };
        match call.name {
            "TaskCreate" => self.create(&v, created_id(call.result)),
            "TaskUpdate" if !deleted(&v) => self.update(&v),
            "TaskUpdate" => {
                let id = target(&v);
                self.tasks.retain(|t| Some(&t.id) != id.as_ref());
            }
            "TaskStop" => {
                let id = target(&v);
                if let Some(t) = self.tasks.iter_mut().find(|t| Some(&t.id) == id.as_ref()) {
                    t.status = Status::Cancelled;
                }
            }
            name => {
                self.replace(name, &v);
            }
        }
    }

    fn progress(&self) -> Progress {
        let all = || self.tasks.iter().chain(&self.todos).chain(&self.plan);
        Progress {
            done: all().filter(|t| t.status == Status::Completed).count(),
            total: all().count(),
        }
    }
}

/// `deriveTasks`: the list as it stands after every call.
pub fn derive_tasks<'a>(calls: impl IntoIterator<Item = Call<'a>>) -> List {
    let mut lists = Lists::default();
    calls.into_iter().for_each(|c| lists.apply(&c));
    lists.finish()
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Progress {
    pub done: usize,
    pub total: usize,
}

/// `deriveTaskProgressByTurn`: the running count after each turn, one entry
/// per turn, in one pass. `None` until a turn has touched a task; the bar
/// also hides at a `total` of 0 (every task deleted).
pub fn progress_by_turn(turns: &[CompletedTurnData]) -> Vec<Option<Progress>> {
    let mut lists = Lists::default();
    let mut any = false;
    turns
        .iter()
        .map(|turn| {
            Call::saved(turn).for_each(|c| lists.apply(&c));
            any |= has_task_activity(turn.activities.iter().map(|a| a.tool_name.as_str()));
            any.then(|| lists.progress())
        })
        .collect()
}

/// `deriveTaskStateFromEntries`.
pub fn derive(calls: &[Call]) -> Tracked {
    let mut lists = Lists::default();
    let mut out = Archive::default();
    // Sequence numbers of the to-do and plan lists being shown.
    let mut shown: [Option<usize>; 2] = [None; 2];
    let mut gone: Vec<Task> = Vec::new();
    for call in calls {
        let slot = match call.name {
            "update_plan" => 1,
            "TodoWrite" | "update_steps" => 0,
            "TaskCreate" | "TaskUpdate" | "TaskStop" => 2,
            _ => continue,
        };
        let Ok(v) = serde_json::from_str::<Value>(call.input) else {
            continue;
        };
        match call.name {
            "TaskCreate" => {
                out.cleared(&mut lists, &mut gone);
                lists.create(&v, created_id(call.result));
            }
            "TaskUpdate" if !deleted(&v) => lists.update(&v),
            "TaskUpdate" => {
                let id = target(&v);
                if let Some(i) = lists.tasks.iter().position(|t| Some(&t.id) == id.as_ref()) {
                    gone.push(lists.tasks.remove(i));
                }
            }
            "TaskStop" => {
                let id = target(&v);
                if let Some(t) = lists.tasks.iter_mut().find(|t| Some(&t.id) == id.as_ref()) {
                    t.status = Status::Cancelled;
                    gone.push(t.clone());
                }
            }
            name => {
                let kind = ["todo", "plan"][slot];
                let note = lists.note.clone().filter(|_| slot == 1);
                let old = if slot == 1 { &lists.plan } else { &lists.todos }.clone();
                if !lists.replace(name, &v) {
                    continue;
                }
                let new = if slot == 1 { &lists.plan } else { &lists.todos };
                match shown[slot] {
                    Some(seq) if new.is_empty() || replaced(&old, new) => {
                        out.push(kind, seq, old, note);
                        shown[slot] = (!new.is_empty()).then(|| out.next());
                    }
                    None if !new.is_empty() => shown[slot] = Some(out.next()),
                    _ => {}
                }
            }
        }
    }
    out.cleared(&mut lists, &mut gone);

    // The last sighting of each agent call wins, in launch order.
    let mut order: Vec<&Call> = Vec::new();
    for call in calls.iter().filter(|c| c.agent()) {
        match order.iter_mut().find(|c| c.id == call.id) {
            Some(slot) => *slot = call,
            None => order.push(call),
        }
    }
    let mut agents = Vec::new();
    for call in order {
        let mut run = agent_run(call);
        if run.agent.as_ref().is_some_and(|a| is_live(&a.status)) {
            agents.push(run);
        } else {
            run.id = format!("subagent-{}", call.id);
            run.seq = out.next();
            out.history.push(run);
        }
    }
    Tracked {
        current: lists.finish(),
        history: out.history,
        agents,
        group: Vec::new(),
    }
}

/// `mergeSubagentTaskRuns`: join durable run rows to the calls that launched
/// them, keeping each call's checklist. Codex workers can share one call, so
/// theirs stay separate.
pub fn merge(mut state: Tracked, rows: &[SubagentRun]) -> Tracked {
    let mut seq = state.history.iter().map(|r| r.seq).max().unwrap_or(0);
    let mut used: HashSet<String> = HashSet::new();
    let (mut live, mut finished) = (Vec::new(), Vec::new());
    for row in rows {
        let n = &row.native;
        let previous = (n.harness != "codex")
            .then(|| {
                let by = |id: &str| {
                    state.agents.iter().chain(&state.history).find(|r| {
                        let a = r.agent.as_ref();
                        a.and_then(|a| a.tool.as_deref()) == Some(id)
                            || a.and_then(|a| a.native.as_deref()) == Some(id)
                    })
                };
                by(n.tool_use_id.as_deref().unwrap_or(&n.run_id)).or_else(|| by(&n.run_id))
            })
            .flatten();
        if let Some(p) = previous {
            used.insert(p.id.clone());
        }
        let before = previous.and_then(|p| p.agent.as_ref());
        let parent = n.parent_run_id.as_ref().map(|id| {
            rows.iter()
                .find(|r| r.native.harness == n.harness && r.native.run_id == *id)
                .and_then(|r| r.native.assignment.clone())
                .unwrap_or_else(|| id.clone())
        });
        let status = n
            .status
            .clone()
            .or_else(|| before.map(|a| a.status.clone()))
            .unwrap_or_else(|| "unknown".into());
        let going = is_live(&status);
        let mut run = Run {
            id: format!("{}:{}", n.harness, n.run_id),
            seq: 0,
            label: n
                .assignment
                .clone()
                .filter(|s| !s.is_empty())
                .or_else(|| previous.and_then(|p| p.label.clone()))
                .or_else(|| Some(n.run_id.clone())),
            tip: n
                .assignment
                .clone()
                .or_else(|| previous.and_then(|p| p.tip.clone())),
            list: previous.map(|p| p.list.clone()).unwrap_or_default(),
            agent: Some(Agent {
                status,
                native: Some(n.run_id.clone()),
                harness: Some(n.harness.clone()),
                summary: n
                    .summary
                    .clone()
                    .or_else(|| before.and_then(|a| a.summary.clone())),
                report: row
                    .report_summary
                    .clone()
                    .map(|s| (row.report_kind.clone().unwrap_or_default(), s)),
                updated: Some(row.updated_at.clone()),
                parent,
                linked: row.linked_session_id.clone(),
                tool: n
                    .tool_use_id
                    .clone()
                    .or_else(|| before.and_then(|a| a.tool.clone())),
                model: n
                    .model
                    .clone()
                    .or_else(|| before.and_then(|a| a.model.clone())),
                kind: before.and_then(|a| a.kind.clone()),
            }),
        };
        if going {
            live.push(run);
        } else {
            seq += 1;
            run.seq = seq;
            run.id.insert_str(0, "subagent-");
            finished.push(run);
        }
    }
    state.agents.retain(|r| !used.contains(&r.id));
    state.history.retain(|r| !used.contains(&r.id));
    state.agents.extend(live);
    state.history.extend(finished);
    state
}

/// `finalizeTaskState`: a session nobody is working in keeps its open list
/// and agents as history.
pub fn finalize(mut state: Tracked) -> Tracked {
    let mut seq = state.history.iter().map(|r| r.seq).max().unwrap_or(0);
    let current = std::mem::take(&mut state.current);
    if !current.tasks.is_empty() {
        seq += 1;
        state.history.push(Run {
            id: format!("final-current-{seq}"),
            seq,
            label: Some(t("modals", "tasks_open_label").to_owned()),
            list: List {
                note: None,
                ..current
            },
            ..Default::default()
        });
    }
    for mut run in std::mem::take(&mut state.agents) {
        seq += 1;
        run.seq = seq;
        run.id.insert_str(0, "final-subagent-");
        state.history.push(run);
    }
    state
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use claudette::model::TurnToolActivity;
    use serde_json::json;

    pub(crate) fn call(id: &str, name: &str, input: Value, result: &str) -> ToolCall {
        ToolCall {
            id: id.into(),
            name: name.into(),
            input: input.to_string(),
            result: Some(result.into()),
            is_error: false,
        }
    }

    fn run(calls: &[ToolCall]) -> Tracked {
        derive(
            &calls
                .iter()
                .map(|c| Call::live(c, None))
                .collect::<Vec<_>>(),
        )
    }

    fn texts(list: &List) -> Vec<(&str, Status)> {
        list.tasks
            .iter()
            .map(|t| (t.text.as_str(), t.status))
            .collect()
    }

    pub(crate) fn row(id: &str, tool: Option<&str>, status: &str) -> SubagentRun {
        SubagentRun {
            session_id: "cs".into(),
            native: claudette::model::SubagentRunUpdate {
                harness: "claude".into(),
                run_id: id.into(),
                status: Some(status.into()),
                tool_use_id: tool.map(str::to_owned),
                ..Default::default()
            },
            linked_session_id: None,
            report_kind: None,
            report_summary: None,
            updated_at: "2026-12-21T00:00:00Z".into(),
            revision: 1,
        }
    }

    #[test]
    fn created_tasks_keep_their_title_through_updates() {
        let s = run(&[
            call(
                "1",
                "TaskCreate",
                json!({"subject": "Build", "description": "long"}),
                "Task #3 created",
            ),
            call(
                "2",
                "TaskCreate",
                json!({"description": "Test"}),
                r#"{"task_id": 4}"#,
            ),
            call(
                "3",
                "TaskUpdate",
                json!({"taskId": "3", "status": "inProgress", "description": "essay"}),
                "",
            ),
            call(
                "4",
                "TaskUpdate",
                json!({"taskId": 9, "status": "completed"}),
                "",
            ),
        ]);
        assert_eq!(
            texts(&s.current),
            [
                ("Build", Status::InProgress),
                ("Test", Status::Pending),
                ("Task #9", Status::Completed)
            ]
        );
        assert_eq!((s.current.done(), s.current.active()), (1, Some(0)));
        assert!(s.history.is_empty());
    }

    #[test]
    fn clearing_every_task_archives_the_batch_but_a_partial_clear_does_not() {
        let make = |id: &str, n: &str| {
            call(
                id,
                "TaskCreate",
                json!({"subject": n}),
                &format!("task {id}"),
            )
        };
        let del = |id: &str| {
            call(
                "d",
                "TaskUpdate",
                json!({"taskId": id, "status": "deleted"}),
                "",
            )
        };
        let s = run(&[
            make("1", "a"),
            make("2", "b"),
            del("1"),
            del("2"),
            make("3", "c"),
        ]);
        assert_eq!(texts(&s.current), [("c", Status::Pending)]);
        assert_eq!(s.history.len(), 1);
        assert_eq!(s.history[0].list.tasks.len(), 2);
        assert_eq!(s.history[0].title(), "Run 1");
        let s = run(&[make("1", "a"), make("2", "b"), del("1"), make("3", "c")]);
        assert_eq!(s.current.tasks.len(), 2);
        assert!(s.history.is_empty());
    }

    #[test]
    fn a_new_todo_list_archives_the_old_one() {
        let todos = |items: &[(&str, &str)]| {
            let rows: Vec<_> = items
                .iter()
                .map(|(c, s)| json!({"content": c, "status": s}))
                .collect();
            call("t", "TodoWrite", json!({ "todos": rows }), "")
        };
        let s = run(&[
            todos(&[("One", "pending"), ("Two", "pending")]),
            todos(&[("one", "completed"), ("Two", "completed")]),
            todos(&[("Three", "in_progress"), ("Four", "pending")]),
        ]);
        assert_eq!(s.current.tasks.len(), 2);
        assert_eq!(s.history.len(), 1);
        assert_eq!(s.history[0].list.done(), 2);
    }

    #[test]
    fn a_plan_has_one_step_in_progress_and_a_note() {
        let plan = json!({"explanation": " why ", "plan": [
        {"step": "a", "status": "in_progress"}, {"step": "b", "status": "inProgress"}]});
        let s = run(&[call("p", "update_plan", plan, "")]);
        assert_eq!(s.current.note.as_deref(), Some("why"));
        assert_eq!(
            texts(&s.current),
            [("a", Status::InProgress), ("b", Status::Pending)]
        );
    }

    #[test]
    fn durable_runs_join_their_launching_call_and_finish_into_history() {
        let calls = [ToolCall {
            result: None,
            ..call("tool-1", "Agent", json!({"subagent_type": "Explore"}), "")
        }];
        let before = run(&calls);
        assert_eq!(before.agents.len(), 1);
        let live = merge(before.clone(), &[row("r1", Some("tool-1"), "running")]);
        assert_eq!(live.agents.len(), 1);
        let agent = live.agents[0].agent.as_ref().unwrap();
        assert_eq!(agent.kind.as_deref(), Some("Explore"));
        assert_eq!(agent.native.as_deref(), Some("r1"));
        let done = merge(before, &[row("r1", Some("tool-1"), "completed")]);
        assert!(done.agents.is_empty());
        assert_eq!(done.history.len(), 1);
        // Nobody is working here any more: open work becomes history.
        assert_eq!(finalize(live).history.len(), 1);
    }

    fn activity(c: &ToolCall) -> TurnToolActivity {
        serde_json::from_value(json!({
            "id": c.id, "checkpoint_id": "", "tool_use_id": c.id, "tool_name": c.name,
            "input_json": c.input, "result_text": c.result, "summary": "", "sort_order": 0,
            "assistant_message_ordinal": 0, "agent_tool_calls_json": "[]",
        }))
        .unwrap()
    }

    #[test]
    fn progress_accumulates_over_turns_and_starts_at_the_first_task() {
        let turn = |calls: &[ToolCall]| {
            let activities = calls.iter().map(activity).collect();
            CompletedTurnData {
                checkpoint_id: String::new(),
                message_id: String::new(),
                turn_index: 0,
                message_count: 0,
                commit_hash: None,
                activities,
            }
        };
        let make = |id: &str| {
            call(
                id,
                "TaskCreate",
                json!({ "subject": id }),
                &format!("task {id}"),
            )
        };
        let set = |id: &str, status: &str| {
            call(
                "u",
                "TaskUpdate",
                json!({"taskId": id, "status": status}),
                "",
            )
        };
        let turns = [
            turn(&[call("r", "Read", json!({}), "")]),
            turn(&[make("1"), make("2")]),
            turn(&[]),
            turn(&[
                set("1", "completed"),
                call("s", "TaskStop", json!({"task_id": "2"}), ""),
            ]),
            turn(&[make("3")]),
            turn(&[
                set("1", "deleted"),
                set("2", "deleted"),
                set("3", "deleted"),
            ]),
        ];
        let at = |done, total| Some(Progress { done, total });
        assert_eq!(
            progress_by_turn(&turns),
            [None, at(0, 2), at(0, 2), at(1, 2), at(1, 3), at(0, 0)]
        );
        let list = derive_tasks(turns[..5].iter().flat_map(Call::saved));
        assert_eq!((list.done(), list.tasks.len()), (1, 3));
        assert!(!has_task_activity(["Read", "Agent"]));
        assert!(has_task_activity(["Read", "update_steps"]));
    }
}
