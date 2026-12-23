//! Native terminals: Ghostty's VT engine, portable-pty sessions, the
//! split-pane tree, and the egui renderer.
//!
//! [`Terminals`] owns every live pane. It lives in `AppState`, so PTYs
//! survive switching workspaces, the dashboard and Settings; it is pumped
//! once per frame from `App::ui` whether or not a terminal is on screen.
//!
//! Tab semantics are persisted: rows in
//! `terminal_tabs` show in the workspace strip only once explicitly opened
//! ("revealed"); `+ Terminal` always creates a row; closing a tab deletes
//! its row and kills its shells; a shell exiting closes its pane, and the
//! last pane's exit closes the tab.

pub mod actions;
mod clipboard;
mod echo;
pub mod engine;
pub mod fonts;
mod graphics;
pub mod keys;
pub mod launch;
mod links;
pub(crate) mod open_shells;
pub mod osc;
mod output;
mod overlays;
pub mod pane_tree;
mod placeholders;
pub mod pty_session;
mod remote;
pub(crate) mod restore;
pub mod run;
mod search;
pub mod shell;
pub mod transcript;
pub mod view;
pub mod widget;
#[cfg(unix)]
mod zsh;

use std::collections::{HashMap, HashSet};

use claudette::model::{TerminalTab, TerminalTabKind};

use engine::{GhosttyEngine, GridSize, ImagePlacement, RenderGrid, TerminalEngine};
use pane_tree::{PaneId, PaneNode};
use pty_session::{PtySession, SpawnSpec};

pub use actions::TermAction;
pub use search::SearchState;

/// Most bytes fed to one engine per frame; the rest waits for the next frame.
pub const DRAIN_BUDGET: usize = 256 * 1024;
/// Longest a frame spends on a shell's output. Short lines take far longer
/// per byte than long ones, so bytes alone do not keep a flood smooth.
const DRAIN_TIME: std::time::Duration = std::time::Duration::from_millis(10);
/// Bytes fed between looks at the clock.
const DRAIN_STEP: usize = 16 * 1024;
/// `terminal_font_size` default.
pub const FONT_SIZE_DEFAULT: f32 = 11.0;
pub const FONT_SIZE_MIN: f32 = 8.0;
pub const FONT_SIZE_MAX: f32 = 32.0;

pub fn clamp_font_size(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(FONT_SIZE_MIN, FONT_SIZE_MAX)
    } else {
        FONT_SIZE_DEFAULT
    }
}

/// One revealed terminal tab and its pane layout.
#[derive(Debug, Clone)]
pub struct TabState {
    pub tab: TerminalTab,
    pub tree: PaneNode,
    pub active_pane: PaneId,
}

/// An in-progress mouse selection.
#[derive(Debug, Clone, Copy)]
pub struct DragSelect {
    pub anchor: engine::ScreenPos,
    pub clicks: u8,
}

/// A shell owns a PTY. A transcript has only a read channel.
#[derive(Debug)]
enum Source {
    Shell(Box<PtySession>),
    Remote(crate::backend::remote::pty::RemotePty),
    Transcript(transcript::Tail),
}

pub struct TerminalPane {
    pub id: PaneId,
    pub workspace_id: String,
    pub tab_id: i64,
    pub engine: Box<dyn TerminalEngine>,
    source: Source,
    pub grid: RenderGrid,
    pub search: Option<SearchState>,
    pub drag: Option<DragSelect>,
    /// Only deliver a mouse release to the PTY that received its press.
    mouse_buttons: Vec<engine::MouseButton>,
    textures: HashMap<u32, graphics::CachedImage>,
    pub placements: Vec<ImagePlacement>,
    /// Fractional wheel rows carried between frames.
    pub scroll_accum: f32,
    /// Pointer offset inside the thumb during a scrollbar drag.
    thumb_grab: Option<f32>,
    /// Text-producing key press waiting for its `Event::Text`.
    pub pending_key: Option<engine::KeyInput>,
    pub had_focus: bool,
    /// Last primary press: time, position, click count (multi-click).
    pub last_click: Option<(std::time::Instant, egui::Pos2, u8)>,
    pub exited: bool,
    /// Foreground command (process tracker) or OSC 133 "running".
    pub running: Option<String>,
    pub theme_applied: Option<engine::EngineTheme>,
}

impl std::fmt::Debug for TerminalPane {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TerminalPane")
            .field("id", &self.id)
            .field("tab_id", &self.tab_id)
            .field("source", &self.source)
            .finish_non_exhaustive()
    }
}

impl TerminalPane {
    pub fn write(&mut self, bytes: &[u8]) {
        match &mut self.source {
            Source::Shell(pty) => pty.write(bytes),
            Source::Remote(pty) => pty.write(bytes),
            Source::Transcript(_) => {}
        }
    }

    /// Keys went to the program: take in its echo if it comes at once.
    pub(super) fn await_echo(&mut self, at: std::time::Instant) {
        if let Source::Shell(pty) = &mut self.source
            && pty.await_echo(at)
        {
            self.pump(None);
        }
    }

    pub fn interrupt_foreground(&mut self) -> std::io::Result<()> {
        if let Source::Shell(pty) = &mut self.source {
            pty.interrupt_foreground()?
        }
        Ok(())
    }

    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub fn remote(&self) -> bool {
        matches!(self.source, Source::Remote(_))
    }

    pub fn read_only(&self) -> bool {
        matches!(self.source, Source::Transcript(_))
    }

    /// Why the shell never started, when it did not.
    pub fn spawn_error(&self) -> Option<&str> {
        match &self.source {
            Source::Shell(pty) => pty.spawn_error(),
            _ => None,
        }
    }

    fn resize_pty(&mut self, cols: u16, rows: u16, width: u16, height: u16) {
        match &mut self.source {
            Source::Shell(pty) => pty.resize(cols, rows, width, height),
            Source::Remote(pty) => pty.resize(cols, rows),
            Source::Transcript(_) => {}
        }
    }

    /// Visible text rows (for `terminal_snapshot` and tests).
    pub fn visible_lines(&mut self) -> Vec<String> {
        self.engine.refresh(&mut self.grid);
        self.grid.lines()
    }

    /// Feed pending PTY output; returns whether more is waiting.
    fn pump(&mut self, ctx: Option<&egui::Context>) -> bool {
        let pty = match &mut self.source {
            Source::Shell(pty) => pty,
            Source::Remote(pty) => {
                use tokio::sync::mpsc::error::TryRecvError;
                let mut remaining = DRAIN_BUDGET;
                while remaining > 0 {
                    match pty.read() {
                        Ok(bytes) => {
                            remaining = remaining.saturating_sub(bytes.len());
                            self.engine.feed(&bytes);
                            if let Some(search) = &mut self.search {
                                search.stale = true;
                            }
                            pty.write(&self.engine.take_replies());
                            let _ = self.engine.take_marks();
                        }
                        Err(TryRecvError::Empty) => break,
                        Err(TryRecvError::Disconnected) => {
                            self.exited = true;
                            break;
                        }
                    }
                }
                return remaining == 0;
            }
            Source::Transcript(tail) => {
                let mut remaining = DRAIN_BUDGET;
                while let Ok(chunk) = tail.chunks.try_recv() {
                    self.engine.feed(&chunk);
                    if let Some(search) = &mut self.search {
                        search.stale = true;
                    }
                    let _ = self.engine.take_replies();
                    let _ = self.engine.take_marks();
                    remaining = remaining.saturating_sub(chunk.len());
                    if remaining == 0 {
                        return true;
                    }
                }
                return false;
            }
        };
        let started = std::time::Instant::now();
        let mut fed = 0;
        let mut more = true;
        while more && fed < DRAIN_BUDGET && started.elapsed() < DRAIN_TIME {
            let bytes;
            (bytes, more) = pty.drain(DRAIN_STEP);
            fed += bytes.len();
            self.engine.feed(&bytes);
        }
        if fed > 0 {
            if let Some(search) = &mut self.search {
                search.stale = true;
            }
            let replies = self.engine.take_replies();
            pty.write(&replies);
            let _ = self.engine.take_marks();
        }
        let fg = pty.foreground_command().map(str::to_string);
        if let Some(ctx) = ctx
            && let Some(after) = pty.next_probe(fed > 0)
        {
            ctx.request_repaint_after(after);
        }
        let shell_busy = self.engine.shell_state() == osc::ShellState::Running;
        self.running = running_label(fg, shell_busy);
        if pty.has_exited() {
            self.exited = true;
        }
        more
    }
}

/// The sidebar's line for a busy pane. The PTY says "command" while, or when,
/// the process name is unknown.
fn running_label(foreground: Option<String>, shell_busy: bool) -> Option<String> {
    let unknown = || crate::i18n::t("sidebar", "command_running_placeholder").to_owned();
    match foreground {
        Some(name) if name != "command" => Some(name),
        Some(_) => Some(unknown()),
        None => shell_busy.then(unknown),
    }
}

#[derive(Default)]
pub struct Terminals {
    pub jobs: Vec<crate::backend::background_tasks::Job>,
    pub transcripts: HashMap<String, TerminalTab>,
    /// Revealed tabs per workspace, in strip order.
    pub tabs: HashMap<String, Vec<TabState>>,
    /// Every `terminal_tabs` row per workspace, as last loaded.
    pub db_tabs: HashMap<String, Vec<TerminalTab>>,
    pub loaded: HashSet<String>,
    pub active_tab: HashMap<String, i64>,
    pub panes: HashMap<PaneId, TerminalPane>,
    /// Workspaces with a tab creation in flight (double clicks open one).
    pub creating: HashSet<String>,
    /// Commands waiting for a workspace's new shell.
    pub commands: HashMap<String, Vec<String>>,
    /// The pane holding keyboard focus last frame.
    pub keyboard_focus: Option<PaneId>,
    /// A pane that should take keyboard focus on its next draw.
    pub focus_request: Option<PaneId>,
    pub font_size: Option<f32>,
    /// The last terminal search, offered again on the next Cmd+F.
    pub search_query: String,
    /// Woken by PTY reader threads; set once the app starts.
    pub ctx: Option<egui::Context>,
    next_id: PaneId,
}

impl std::fmt::Debug for Terminals {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Terminals")
            .field("tabs", &self.tabs.len())
            .field("panes", &self.panes.len())
            .finish_non_exhaustive()
    }
}

/// What `pump` reports so the caller can update the DB and the view.
#[derive(Debug, Default, PartialEq)]
pub struct PumpOutcome {
    /// Tabs whose last shell exited: `(workspace_id, tab_id)`.
    pub closed_tabs: Vec<(String, i64)>,
    pub more_pending: bool,
    pub input_rejected: bool,
}

impl Terminals {
    /// Every running shell, for quit to end along with what it started.
    pub fn shell_pids(&self) -> Vec<u32> {
        let pids = self.panes.values().filter_map(|pane| match &pane.source {
            Source::Shell(pty) => pty.live_pid(),
            _ => None,
        });
        pids.collect()
    }

    pub fn next_id(&mut self) -> PaneId {
        self.next_id += 1;
        self.next_id
    }

    pub fn font_size(&self) -> f32 {
        clamp_font_size(self.font_size.unwrap_or(FONT_SIZE_DEFAULT))
    }

    pub fn workspace_tabs(&self, ws: &str) -> &[TabState] {
        self.tabs.get(ws).map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn tab(&self, ws: &str, tab_id: i64) -> Option<&TabState> {
        self.workspace_tabs(ws).iter().find(|t| t.tab.id == tab_id)
    }

    pub fn tab_mut(&mut self, ws: &str, tab_id: i64) -> Option<&mut TabState> {
        self.tabs
            .get_mut(ws)
            .and_then(|v| v.iter_mut().find(|t| t.tab.id == tab_id))
    }

    pub fn active_tab_id(&self, ws: &str) -> Option<i64> {
        let id = *self.active_tab.get(ws)?;
        self.tab(ws, id).map(|t| t.tab.id)
    }

    /// The active pane of the workspace's active tab.
    pub fn active_pane_id(&self, ws: &str) -> Option<PaneId> {
        let tab = self.tab(ws, self.active_tab_id(ws)?)?;
        Some(tab.active_pane)
    }

    /// Foreground commands running in this workspace's terminals (the
    /// sidebar's "N running" summary).
    pub fn running_commands(&self, ws: &str) -> Vec<(PaneId, String)> {
        let mut v: Vec<(u64, String)> = self
            .panes
            .values()
            .filter(|p| p.workspace_id == ws)
            .filter_map(|p| p.running.clone().map(|r| (p.id, r)))
            .collect();
        v.sort();
        v
    }

    /// Spawn a shell for a new pane in `tab_id`.
    pub fn spawn_pane(
        &mut self,
        ctx: &egui::Context,
        ws: &str,
        tab_id: i64,
        spec: SpawnSpec,
    ) -> Result<PaneId, String> {
        let size = GridSize {
            cols: spec.cols,
            rows: spec.rows,
            cell_w_px: 8,
            cell_h_px: 16,
        };
        let engine = GhosttyEngine::new(size)?;
        let pty = PtySession::spawn(spec, ctx.clone())?;
        Ok(self.insert_pane(ws, tab_id, engine, Source::Shell(Box::new(pty))))
    }

    /// Retry a pane whose shell failed: a new PTY and screen in place.
    pub fn respawn(
        &mut self,
        ctx: &egui::Context,
        pane: PaneId,
        spec: SpawnSpec,
    ) -> Result<(), String> {
        let Some(pane) = self.panes.get_mut(&pane) else {
            return Ok(());
        };
        // A default size, so the next draw resizes the new PTY to the pane.
        let engine = GhosttyEngine::new(GridSize {
            cols: spec.cols,
            rows: spec.rows,
            cell_w_px: 8,
            cell_h_px: 16,
        })?;
        let pty = PtySession::spawn(spec, ctx.clone())?;
        pane.engine = Box::new(engine);
        pane.source = Source::Shell(Box::new(pty));
        // The new engine takes the theme and the PTY the size on next draw.
        pane.theme_applied = None;
        pane.search = None;
        self.focus_request = Some(pane.id);
        Ok(())
    }

    fn open_transcript(
        &mut self,
        ctx: &egui::Context,
        ws: &str,
        tab_id: i64,
    ) -> Result<PaneId, String> {
        let path = transcript::path(ws).ok_or("Invalid workspace id")?;
        let engine = GhosttyEngine::new(GridSize {
            cols: 80,
            rows: 24,
            cell_w_px: 8,
            cell_h_px: 16,
        })?;
        let tail = transcript::Tail::start(ctx.clone(), path)?;
        Ok(self.insert_pane(ws, tab_id, engine, Source::Transcript(tail)))
    }

    fn insert_pane(
        &mut self,
        ws: &str,
        tab_id: i64,
        engine: GhosttyEngine,
        source: Source,
    ) -> PaneId {
        let id = self.next_id();
        self.insert_with_id(id, ws, tab_id, engine, source)
    }

    /// Remote panes use an id from the main allocator, but their own tab
    /// collection. No remote id or path is ever looked up in the local DB.
    pub(crate) fn open_remote(
        &mut self,
        id: PaneId,
        ws: &str,
        tab_id: i64,
        pty: crate::backend::remote::pty::RemotePty,
    ) -> Result<(), String> {
        let engine = GhosttyEngine::new(GridSize {
            cols: 80,
            rows: 24,
            cell_w_px: 8,
            cell_h_px: 16,
        })?;
        self.insert_with_id(id, ws, tab_id, engine, Source::Remote(pty));
        Ok(())
    }

    fn insert_with_id(
        &mut self,
        id: PaneId,
        ws: &str,
        tab_id: i64,
        engine: GhosttyEngine,
        source: Source,
    ) -> PaneId {
        self.panes.insert(
            id,
            TerminalPane {
                id,
                workspace_id: ws.to_string(),
                tab_id,
                engine: Box::new(engine),
                source,
                grid: RenderGrid::default(),
                search: None,
                drag: None,
                mouse_buttons: Vec::new(),
                textures: HashMap::new(),
                placements: Vec::new(),
                scroll_accum: 0.0,
                thumb_grab: None,
                pending_key: None,
                had_focus: false,
                last_click: None,
                exited: false,
                running: None,
                theme_applied: None,
            },
        );
        id
    }

    /// Reveal a freshly created (or reopened) tab with its first pane.
    pub fn reveal(&mut self, tab: TerminalTab, pane: PaneId) {
        let ws = tab.workspace_id.clone();
        let id = tab.id;
        let list = self.tabs.entry(ws.clone()).or_default();
        if let Some(existing) = list.iter_mut().find(|t| t.tab.id == id) {
            if !self.panes.contains_key(&existing.active_pane) {
                existing.active_pane = pane;
                existing.tree = PaneNode::leaf(pane);
            } else if existing.active_pane != pane {
                self.panes.remove(&pane);
            }
        } else {
            list.push(TabState {
                tab: tab.clone(),
                tree: PaneNode::leaf(pane),
                active_pane: pane,
            });
        }
        let rows = self.db_tabs.entry(ws.clone()).or_default();
        if tab.kind == TerminalTabKind::Pty && !rows.iter().any(|t| t.id == id) {
            rows.push(tab);
        }
        self.focus_request = self.active_pane_id_of(&ws, id);
        self.active_tab.insert(ws, id);
    }

    /// Drop a tab and every pane in it (their PTYs close on drop).
    /// Returns the tab that becomes active, if any remain.
    pub fn remove_tab(&mut self, ws: &str, tab_id: i64) -> Option<i64> {
        let list = self.tabs.get_mut(ws)?;
        let idx = list.iter().position(|t| t.tab.id == tab_id)?;
        let removed = list.remove(idx);
        for id in removed.tree.leaf_ids() {
            self.panes.remove(&id);
        }
        if let Some(rows) = self.db_tabs.get_mut(ws) {
            rows.retain(|t| t.id != tab_id);
        }
        let next = list
            .get(idx)
            .or_else(|| idx.checked_sub(1).and_then(|i| list.get(i)))
            .map(|t| t.tab.id);
        match next {
            Some(n) => {
                if self.active_tab.get(ws) == Some(&tab_id) {
                    self.active_tab.insert(ws.to_string(), n);
                }
            }
            None => {
                self.active_tab.remove(ws);
            }
        }
        if let Some(n) = next
            && self.active_tab_id(ws) == Some(n)
            && let Some(p) = self.active_pane_id_of(ws, n)
        {
            self.focus_request = Some(p);
        }
        next
    }

    fn active_pane_id_of(&self, ws: &str, tab_id: i64) -> Option<PaneId> {
        self.tab(ws, tab_id).map(|t| t.active_pane)
    }

    /// Close one pane. Returns `Some(tab_id)` when it was the tab's last
    /// pane (the caller closes the tab).
    pub fn close_pane(&mut self, pane: PaneId) -> Option<(String, i64)> {
        let (ws, tab_id) = {
            let p = self.panes.get(&pane)?;
            (p.workspace_id.clone(), p.tab_id)
        };
        let tab = self.tab_mut(&ws, tab_id)?;
        match tab.tree.close(pane) {
            Some(focus) => {
                if tab.active_pane == pane {
                    tab.active_pane = focus;
                }
                self.panes.remove(&pane);
                self.focus_request = Some(focus);
                None
            }
            None => Some((ws, tab_id)),
        }
    }

    /// Drain every pane's PTY into its engine (called once per frame).
    pub fn pump(&mut self) -> PumpOutcome {
        let mut out = PumpOutcome::default();
        let mut exited = Vec::new();
        for (id, pane) in &mut self.panes {
            if pane.pump(self.ctx.as_ref()) {
                out.more_pending = true;
            }
            if let Source::Remote(pty) = &mut pane.source {
                out.input_rejected |= pty.take_rejected();
            }
            if pane.exited {
                exited.push(*id);
            }
        }
        exited.sort_unstable();
        for id in exited {
            if let Some((ws, tab)) = self.close_pane(id) {
                self.remove_tab(&ws, tab);
                out.closed_tabs.push((ws, tab));
            }
        }
        out
    }

    /// Hydrated rows for a workspace (from `terminal_tabs`).
    pub fn set_db_tabs(&mut self, ws: &str, tabs: Vec<TerminalTab>) {
        self.loaded.insert(ws.to_string());
        let tabs: Vec<TerminalTab> = tabs
            .into_iter()
            .filter(|t| t.kind == TerminalTabKind::Pty)
            .collect();
        // Keep revealed tabs' metadata (titles) fresh.
        if let Some(list) = self.tabs.get_mut(ws) {
            for t in list.iter_mut() {
                if let Some(row) = tabs.iter().find(|r| r.id == t.tab.id) {
                    t.tab = row.clone();
                }
            }
        }
        self.db_tabs.insert(ws.to_string(), tabs);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn tab(id: i64, ws: &str) -> TerminalTab {
        TerminalTab {
            id,
            workspace_id: ws.into(),
            title: format!("Terminal {id}"),
            kind: TerminalTabKind::Pty,
            is_script_output: false,
            sort_order: 0,
            created_at: String::new(),
            agent_chat_session_id: None,
            agent_tool_use_id: None,
            agent_task_id: None,
            output_path: None,
            task_status: None,
            task_summary: None,
        }
    }

    #[cfg(unix)]
    fn spec(script: &str) -> SpawnSpec {
        SpawnSpec {
            cwd: std::env::temp_dir(),
            cols: 40,
            rows: 5,
            env: Vec::new(),
            program: Some(("/bin/sh".into(), vec!["-c".into(), script.into()])),
            workspace: None,
        }
    }

    #[cfg(unix)]
    #[test]
    fn shell_exit_closes_pane_then_tab() {
        let ctx = egui::Context::default();
        let mut t = Terminals::default();
        let a = t.spawn_pane(&ctx, "w", 1, spec("sleep 30")).unwrap();
        t.reveal(tab(1, "w"), a);
        let b = t
            .spawn_pane(&ctx, "w", 1, spec("printf hi; exit 0"))
            .unwrap();
        let split = t.next_id();
        let st = t.tab_mut("w", 1).unwrap();
        assert!(
            st.tree
                .split(a, pane_tree::SplitDirection::Horizontal, b, split)
        );
        st.active_pane = b;

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while t.panes.contains_key(&b) && std::time::Instant::now() < deadline {
            let out = t.pump();
            assert!(out.closed_tabs.is_empty(), "the other pane keeps the tab");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(!t.panes.contains_key(&b), "exited pane is closed");
        let st = t.tab("w", 1).unwrap();
        assert_eq!(st.tree, PaneNode::leaf(a));
        assert_eq!(st.active_pane, a, "focus falls back to the sibling");

        // Closing the last pane reports the tab for deletion.
        assert_eq!(t.close_pane(a), Some(("w".to_string(), 1)));
        assert_eq!(t.remove_tab("w", 1), None);
        assert!(t.panes.is_empty(), "PTYs are dropped with their tab");
        assert_eq!(t.active_tab_id("w"), None);
    }

    #[cfg(unix)]
    #[test]
    fn removing_the_active_tab_selects_a_neighbour() {
        let ctx = egui::Context::default();
        let mut t = Terminals::default();
        for id in 1..=3 {
            let p = t.spawn_pane(&ctx, "w", id, spec("sleep 30")).unwrap();
            t.reveal(tab(id, "w"), p);
        }
        assert_eq!(t.active_tab_id("w"), Some(3));
        assert_eq!(t.remove_tab("w", 3), Some(2));
        assert_eq!(t.active_tab_id("w"), Some(2));
        assert_eq!(t.remove_tab("w", 1), Some(2));
        assert_eq!(t.workspace_tabs("w").len(), 1);
    }

    #[test]
    fn an_unknown_command_reads_as_running() {
        let unknown = Some("(running)".to_owned());
        assert_eq!(running_label(None, true), unknown);
        assert_eq!(running_label(Some("command".into()), false), unknown);
        assert_eq!(running_label(Some("vim".into()), true), Some("vim".into()));
        assert_eq!(running_label(None, false), None);
    }

    #[test]
    fn db_rows_skip_agent_terminals() {
        let mut t = Terminals::default();
        let mut agent = tab(9, "w");
        agent.kind = TerminalTabKind::AgentTask;
        t.set_db_tabs("w", vec![tab(1, "w"), agent]);
        assert!(t.loaded.contains("w"));
        assert_eq!(t.db_tabs["w"].len(), 1);
        assert_eq!(clamp_font_size(100.0), FONT_SIZE_MAX);
        assert_eq!(clamp_font_size(f32::NAN), FONT_SIZE_DEFAULT);
    }
}
