//! The Agents tab's side of the task tracker:
//! the active session's lists, the workspace's other sessions, the badge and
//! each workspace's own sidebar tab. The lists come from `chat_state::tasks`.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use claudette::model::{ChatSession, CompletedTurnData, SessionStatus, SubagentRun};

use crate::state::{AppState, LiveSegment, RightTab};

pub use crate::chat_state::tasks::{Agent, List, Run, Status, Tracked, is_live};
use crate::chat_state::tasks::{Call, derive, finalize, merge};

/// Another session of the workspace, loaded while the Agents tab is open.
#[derive(Debug, Clone)]
pub struct Other {
    pub session: ChatSession,
    pub tracked: Tracked,
}

#[derive(Debug, Default)]
pub struct Others {
    asked: u64,
    pub loading: bool,
    pub rows: Vec<Other>,
}

#[derive(Debug, Default)]
pub struct TaskUi {
    active: Option<(String, u64, Arc<Tracked>)>,
    listed: Option<(u64, Arc<Workspace>)>,
    others: HashMap<String, Others>,
    /// Expanded history runs, `session:run`.
    pub open: HashSet<String>,
    /// The pane's selected agent.
    pub selected: Option<String>,
    pub scroll: Scroll,
    tabs: RightTabs,
}

impl TaskUi {
    pub fn forget(&mut self, ws: &str) {
        self.others.remove(ws);
        self.tabs.chosen.remove(ws);
    }
}

/// `useActiveTaskScroll`: follow the active task until the user scrolls.
#[derive(Debug, Default)]
pub struct Scroll {
    pub task: Option<String>,
    pub away: bool,
    pub hidden: bool,
    pub jump: bool,
}

/// Each workspace remembers its own right-sidebar tab for the session.
#[derive(Debug, Default)]
struct RightTabs {
    shown: Option<(String, RightTab)>,
    chosen: HashMap<String, RightTab>,
}

/// Call every frame: swaps in the selected workspace's tab, records a tab
/// picked anywhere since, and opens Agents the first time a workspace
/// without a choice has live tasks.
pub fn sync_tab(s: &mut AppState) {
    let Some(ws) = s.selected_workspace.clone() else {
        return;
    };
    match &s.tasks.tabs.shown {
        Some((id, tab)) if *id == ws => {
            if *tab != s.right_tab {
                s.tasks.tabs.chosen.insert(ws.clone(), s.right_tab);
            }
        }
        previous => {
            // Something already asked for a tab along with the switch.
            let asked = previous
                .as_ref()
                .is_some_and(|(_, tab)| *tab != s.right_tab);
            if asked {
                s.tasks.tabs.chosen.insert(ws.clone(), s.right_tab);
            }
            s.right_tab = *s.tasks.tabs.chosen.get(&ws).unwrap_or(&RightTab::Files);
        }
    }
    if !s.tasks.tabs.chosen.contains_key(&ws) {
        let now = tracked(s, &ws);
        if !now.current.tasks.is_empty() || !now.agents.is_empty() {
            s.right_tab = RightTab::Agents;
            s.tasks.tabs.chosen.insert(ws.clone(), RightTab::Agents);
        }
    }
    s.tasks.tabs.shown = Some((ws, s.right_tab));
}

/// The active session's lists, recomputed only when a call, card or run
/// changed.
pub fn tracked(s: &mut AppState, ws: &str) -> Arc<Tracked> {
    let Some(cs) = s.active_session_id(ws).map(str::to_owned) else {
        return Arc::default();
    };
    let turns = s.transcripts.get(&cs).map_or(&[][..], |t| &t.turns);
    let live = s.live.get(&cs).map_or(&[][..], |l| &l.segments);
    let cards = s.agents.cards.get(&cs);
    let runs = s.agents.subagents.get(&cs).map_or(&[][..], |r| r);
    let mut h = DefaultHasher::new();
    (crate::i18n::language(), turns.len()).hash(&mut h);
    turns.last().map(|t| &t.checkpoint_id).hash(&mut h);
    for seg in live {
        if let LiveSegment::Tool(c) = seg {
            (&c.id, c.input.len(), c.result.is_some()).hash(&mut h);
            if let Some(card) = cards.and_then(|m| m.get(&c.id)) {
                (&card.description, &card.meta.agent_status).hash(&mut h);
                card.meta.agent_result_text.hash(&mut h);
                card.nested.hash(&mut h);
            }
        }
    }
    for r in runs {
        (&r.native.run_id, r.revision, &r.updated_at).hash(&mut h);
    }
    let sig = h.finish();
    if let Some((id, at, value)) = &s.tasks.active
        && *id == cs
        && *at == sig
    {
        return value.clone();
    }
    let calls = live.iter().filter_map(|seg| match seg {
        LiveSegment::Tool(c) => Some(Call::live(c, cards.and_then(|m| m.get(&c.id)))),
        _ => None,
    });
    let calls = turns
        .iter()
        .flat_map(Call::saved)
        .chain(calls)
        .collect::<Vec<_>>();
    let mut value = merge(derive(&calls), runs);
    let current = live.iter().filter_map(|seg| match seg {
        LiveSegment::Tool(c) => Some(c.id.as_str()),
        _ => None,
    });
    let saved = turns.iter().rev().map(|t| {
        let ids = t.activities.iter().map(|a| a.tool_use_id.as_str());
        ids.collect::<Vec<_>>()
    });
    value.gather(std::iter::once(current.collect()).chain(saved));
    let value = Arc::new(value);
    s.tasks.active = Some((cs, sig, value.clone()));
    value
}

/// What the tab lists beyond the active session's current work.
#[derive(Debug, Default)]
pub struct Workspace {
    pub lanes: Vec<Other>,
    pub history: Vec<(ChatSession, Vec<Run>)>,
    pub loading: bool,
}

/// Load (or reload) the workspace's other sessions when their list, running
/// state or subagent runs changed, then split them into live lanes and
/// history. Only while the Agents tab is showing, like `historyEnabled`.
pub fn workspace(s: &mut AppState, ws: &str) -> Arc<Workspace> {
    let active = s.active_session_id(ws).map(str::to_owned);
    let mine = tracked(s, ws);
    if s.right_tab == RightTab::Agents {
        let mut h = DefaultHasher::new();
        active.hash(&mut h);
        for c in s.sessions.get(ws).into_iter().flatten() {
            (&c.id, s.session_running(&c.id), c.turn_count).hash(&mut h);
            for r in s.agents.subagents.get(&c.id).into_iter().flatten() {
                (&r.native.run_id, r.revision).hash(&mut h);
            }
        }
        let asked = h.finish();
        let slot = s.tasks.others.entry(ws.to_owned()).or_default();
        if slot.asked != asked {
            slot.asked = asked;
            slot.loading = true;
            s.send(crate::backend::Command::LoadTaskHistory {
                workspace_id: ws.to_owned(),
                skip: active.clone(),
                asked,
            });
        }
    }
    let mut h = DefaultHasher::new();
    (ws, active.as_deref(), Arc::as_ptr(&mine) as usize).hash(&mut h);
    (s.right_tab == RightTab::Agents).hash(&mut h);
    if let Some(slot) = s.tasks.others.get(ws) {
        (slot.asked, slot.loading, slot.rows.len()).hash(&mut h);
    }
    let key = h.finish();
    if let Some((at, value)) = &s.tasks.listed
        && *at == key
    {
        return value.clone();
    }
    let value = Arc::new(list(s, ws, active.as_deref(), &mine));
    s.tasks.listed = Some((key, value.clone()));
    value
}

fn list(s: &AppState, ws: &str, active: Option<&str>, mine: &Tracked) -> Workspace {
    let mut out = Workspace::default();
    let own = active.and_then(|id| s.sessions.get(ws)?.iter().find(|c| c.id == id));
    if !mine.history.is_empty()
        && let Some(session) = own
    {
        out.history.push((session.clone(), mine.history.clone()));
    }
    if s.right_tab != RightTab::Agents {
        return out;
    }
    let Some(slot) = s.tasks.others.get(ws) else {
        return out;
    };
    out.loading = slot.loading;
    for row in &slot.rows {
        if active == Some(row.session.id.as_str()) {
            continue;
        }
        let live = s.session_running(&row.session.id)
            || row
                .tracked
                .agents
                .iter()
                .any(|r| r.agent.as_ref().is_some_and(|a| a.updated.is_some()));
        let (lane, history) = if live {
            let t = &row.tracked;
            (
                !t.current.tasks.is_empty() || !t.agents.is_empty(),
                t.history.clone(),
            )
        } else {
            (false, finalize(row.tracked.clone()).history)
        };
        if lane {
            out.lanes.push(row.clone());
        }
        if !history.is_empty() {
            out.history.push((row.session.clone(), history));
        }
    }
    // Active sessions in tab order, then archived ones.
    out.history
        .sort_by_key(|(c, _)| (c.status != SessionStatus::Active, c.sort_order));
    out
}

/// The Agents tab's badge: every task the tab would list, and a subagent
/// without a list as one.
pub fn badge(s: &mut AppState, ws: &str) -> usize {
    let others = workspace(s, ws);
    tracked(s, ws).weight()
        + others
            .lanes
            .iter()
            .map(|o| o.tracked.weight())
            .sum::<usize>()
        + others
            .history
            .iter()
            .flat_map(|(_, runs)| runs)
            .map(Run::weight)
            .sum::<usize>()
}

pub fn loaded(s: &mut AppState, ws: &str, asked: u64, rows: Vec<Other>) {
    if let Some(slot) = s.tasks.others.get_mut(ws)
        && slot.asked == asked
    {
        slot.loading = false;
        slot.rows = rows;
    }
}

/// A session's saved turns and runs, reduced off the UI thread.
pub fn reduce(session: ChatSession, turns: &[CompletedTurnData], runs: &[SubagentRun]) -> Other {
    let calls = turns.iter().flat_map(Call::saved).collect::<Vec<_>>();
    Other {
        session,
        tracked: merge(derive(&calls), runs),
    }
}

#[cfg(test)]
pub(crate) mod tests;
