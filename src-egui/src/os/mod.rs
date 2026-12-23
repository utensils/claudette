//! Native OS services: the macOS menu bar (`menu`), the system tray
//! (`tray`), attention / turn-complete notifications (`notifications`) and
//! the CLI IPC server (`ipc`), plus the live keymap they share.
//!
//! [`OsServices`] is owned by the app and pumped from `App::logic`, which
//! eframe runs even while the window is hidden or minimized, so tray
//! clicks, IPC requests and notifications keep working in the background.
//! Native callbacks (menu items, tray items, IPC connections) never touch
//! UI state directly: they post an [`OsEvent`] on a channel and wake the
//! UI thread with `request_repaint`.
//!
//! Privacy-prompt contract: none of this touches audio, the microphone or
//! Speech at launch. The menu and tray are AppKit objects; the IPC server
//! is a local socket; notification helpers run only when an agent needs
//! the user or finishes.

pub mod background;
pub mod boot_probation;
pub mod clipboard;
pub mod data_lock;
pub mod ipc;
pub mod ipc_agents;
pub mod ipc_child_runs;
pub mod ipc_docs;
pub mod ipc_factory;
pub mod ipc_interact;
pub mod ipc_plugins;
pub mod ipc_routines;
pub mod ipc_send;
pub mod ipc_snapshot;
pub mod menu;
pub mod notifications;
#[cfg(all(test, unix))]
mod packaging_tests;
pub mod reopen;
mod share;
pub mod teammate;
pub mod toast;
pub mod tray;
pub mod tray_sni;

#[cfg(test)]
pub(crate) mod fixtures;

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};

use egui::ViewportCommand;

use crate::backend::{Backend, Command, Event, PromptKind, ToastKind, TurnUpdate};
use crate::keymap::{Keymap, ShellCmd};
use crate::state::{Action, AppState, Pane, View};
use notifications::Kind;

/// Something a native callback wants the UI thread to do.
pub enum OsEvent {
    /// A menu-bar or tray item. `from_key`: fired by its accelerator.
    #[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
    Menu {
        id: String,
        from_key: bool,
    },
    Ipc(ipc::UiRequest),
}

/// The sending side native callbacks hold.
#[derive(Clone)]
pub struct OsChannel {
    tx: Sender<OsEvent>,
    ctx: egui::Context,
}

impl OsChannel {
    pub fn send(&self, e: OsEvent) {
        if self.tx.send(e).is_ok() {
            self.ctx.request_repaint();
        }
    }
}

/// App actions owned by the OS layer.
#[derive(Debug, Clone, PartialEq)]
pub enum OsAction {
    ShowShortcuts,
    CloseShortcuts,
    /// Quit, asking first while agents run (`quit-app` in `main.rs`).
    Quit,
    QuitConfirmed,
    CloseWindow,
    OpenLogs,
    OpenUrl(String),
    Share(PathBuf),
}

/// The Keyboard Shortcuts modal.
#[derive(Debug, Clone, Default)]
pub struct ShortcutsModal {
    pub search: String,
    /// Focus the search field on the next frame.
    pub focus: bool,
}

/// One fired notification (kept for the debug server and tests).
#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    pub kind: Kind,
    pub workspace_id: Option<String>,
    pub banner: bool,
    pub sound: String,
    pub command: bool,
}

/// OS-layer state that lives in `AppState` (views and the debug server
/// read it).
#[derive(Debug, Default)]
pub struct OsUi {
    pub keymap: Keymap,
    keymap_key: Vec<(String, String)>,
    /// Bumped whenever the keymap is re-resolved (the menu relabels then).
    pub keymap_gen: u64,
    pub shortcuts: Option<ShortcutsModal>,
    pub devtools: Option<crate::views::devtools::Inspector>,
    pub notices: VecDeque<Notice>,
    pub ipc: Option<IpcStatus>,
    pub menu_installed: bool,
    pub tray_installed: bool,
    pub tray: Option<tray::TrayModel>,
    /// Prompts (by tool use id) the tray and Dock leave alone: a factory
    /// subagent's, and those already acknowledged from the tray.
    pub muted_prompts: std::collections::HashSet<String>,
    /// Menu / tray ids queued by the debug server.
    pub inbox: Vec<(String, bool)>,
    /// Chords re-injected this session (debug).
    pub reinjected: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct IpcStatus {
    pub socket: String,
    pub discovery: PathBuf,
    pub isolated: bool,
}

impl OsUi {
    /// Re-resolve the keymap when a `keybinding:*` (or legacy voice) key
    /// changed, so a rebind in Settings takes effect on the next key press.
    pub fn refresh_keymap(&mut self, settings: &std::collections::HashMap<String, String>) {
        let mut key: Vec<(String, String)> = settings
            .iter()
            .filter(|(k, _)| k.starts_with("keybinding:") || k.ends_with("_hotkey"))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        key.sort();
        if key != self.keymap_key || self.keymap.bound.is_empty() {
            self.keymap = Keymap::from_settings(settings);
            self.keymap_key = key;
            self.keymap_gen += 1;
        }
    }
}

/// Launch options from the command line.
#[derive(Debug, Clone)]
pub struct OsOptions {
    pub ipc: bool,
    /// `--data-dir` / `CLAUDETTE_DATA_DIR` override in effect.
    pub isolated: bool,
    pub data_dir: PathBuf,
}

/// Run a keymap / menu command against the UI state.
pub fn run_shell(s: &mut AppState, cmd: ShellCmd, ui_font_size: f32) {
    use crate::terminal::TermAction as T;
    let ws_view = (s.view == View::Workspace)
        .then(|| s.selected_workspace.clone())
        .flatten();
    if ws_view.as_deref().is_some_and(|id| s.is_archived(id))
        && matches!(
            cmd,
            ShellCmd::NewTab
                | ShellCmd::CloseTab
                | ShellCmd::NewTerminalTab
                | ShellCmd::ToggleTerminal
                | ShellCmd::ToggleRight
                | ShellCmd::FocusToggle
                | ShellCmd::TerminalFocusChat
                | ShellCmd::TogglePlan
                | ShellCmd::OpenFinder
        )
    {
        return;
    }
    let term_size = s.terminals.font_size();
    match cmd {
        ShellCmd::ToggleLeft => s.act(Action::ToggleLeft),
        ShellCmd::ToggleRight => s.act(Action::ToggleRight),
        ShellCmd::OpenWorkspaceFinder => {
            if s.palette.as_ref().is_some_and(|p| p.workspace_search) {
                s.palette = None;
            } else {
                s.act(Action::OpenWorkspaceFinder);
            }
        }
        ShellCmd::OpenCommandPalette | ShellCmd::OpenFinder => {
            if s.palette.as_ref().is_some_and(|p| !p.workspace_search) || s.finder.is_some() {
                s.palette = None;
                s.finder = None;
            } else if cmd == ShellCmd::OpenCommandPalette {
                s.act(Action::OpenPalette);
            } else if s.selected_workspace.is_some() {
                s.act(Action::OpenFinder);
            }
        }
        ShellCmd::FindChat | ShellCmd::TogglePlan => {
            // Find needs the transcript on screen; plan mode does not.
            if let Some(ws) = ws_view
                && (cmd == ShellCmd::TogglePlan || matches!(s.pane(&ws), Pane::Chat))
                && let Some(cs) = s.active_session_id(&ws).map(str::to_owned)
            {
                if cmd == ShellCmd::FindChat {
                    s.agents.find.entry(ws).or_default().open();
                } else {
                    crate::views::chat::toggle_plan(s, &cs);
                }
            }
        }
        ShellCmd::OpenSettings => s.act(Action::OpenSettings),
        ShellCmd::ToggleTerminal | ShellCmd::FocusToggle => {
            if let Some(ws) = ws_view {
                s.act(Action::Terminal(T::Toggle(ws)));
            }
        }
        ShellCmd::TerminalFocusChat => {
            if let Some(ws) = s.selected_workspace.clone() {
                s.act(Action::Terminal(T::Toggle(ws)));
            }
        }
        ShellCmd::NewTerminalTab => {
            if let Some(ws) = s.selected_workspace.clone() {
                s.act(Action::Terminal(T::New(ws)));
            }
        }
        ShellCmd::CloseTab => close_tab(s),
        ShellCmd::CycleTab(forward) => {
            if let Some(ws) = ws_view {
                crate::views::chat::cycle_tab(s, &ws, forward);
            }
        }
        ShellCmd::NewTab => {
            if let Some(ws) = ws_view {
                if matches!(s.pane(&ws), Pane::File { .. }) {
                    s.act(Action::Explorer(crate::explorer::Intent::Create {
                        ws,
                        parent: String::new(),
                    }));
                } else {
                    s.act(Action::NewSession(ws));
                }
            }
        }
        ShellCmd::Jump(index) => crate::views::sidebar::jump(s, index),
        ShellCmd::NewWorkspace => {
            let repo = s
                .sidebar
                .project
                .clone()
                .or_else(|| s.selected_local().map(|w| w.repository_id.clone()))
                .or_else(|| s.repos.first().map(|r| r.id.clone()));
            s.act(Action::ShowNewWorkspace(repo));
        }
        ShellCmd::ZoomIn => s.act(Action::SetUiFontSize(ui_font_size + 1.0)),
        ShellCmd::ZoomOut => s.act(Action::SetUiFontSize(ui_font_size - 1.0)),
        ShellCmd::ResetZoom => s.act(Action::SetUiFontSize(crate::theme::UI_FONT_SIZE_DEFAULT)),
        ShellCmd::TerminalZoomIn => s.act(Action::Terminal(T::SetFontSize(term_size + 1.0))),
        ShellCmd::TerminalZoomOut => s.act(Action::Terminal(T::SetFontSize(term_size - 1.0))),
        ShellCmd::ShowShortcuts => s.act(Action::Os(OsAction::ShowShortcuts)),
    }
}

/// File › Close Tab, including the native menu's reinjected accelerator.
/// A focused terminal handles its own close-pane chord first.
fn close_tab(s: &mut AppState) {
    let Some(ws) = s
        .selected_workspace
        .clone()
        .filter(|_| s.view == View::Workspace)
    else {
        return;
    };
    match s.panes.get(&ws) {
        Some(Pane::File { path }) => s.act(Action::CloseFileTab {
            workspace_id: ws,
            path: path.clone(),
        }),
        Some(Pane::Terminal) => {
            if let Some(tab_id) = s.terminals.active_tab_id(&ws) {
                s.act(Action::Terminal(crate::terminal::TermAction::CloseTab {
                    workspace_id: ws,
                    tab_id,
                }));
            }
        }
        Some(Pane::Chat) | None => {
            if let Some(cs) = s.active_session_id(&ws).map(str::to_string) {
                s.act(Action::CloseSession {
                    workspace_id: ws,
                    chat_session_id: cs,
                });
            }
        }
        _ => s.act(Action::ClosePane(ws)),
    }
}

/// A menu item clicked (or fired by a key the shell does not re-inject).
pub fn run_menu(s: &mut AppState, cmd: menu::MenuCmd, ui_font_size: f32) {
    use menu::MenuCmd as M;
    match cmd {
        M::Settings => run_shell(s, ShellCmd::OpenSettings, ui_font_size),
        M::Quit => s.act(Action::Os(OsAction::Quit)),
        M::NewWorkspace => run_shell(s, ShellCmd::NewWorkspace, ui_font_size),
        M::NewChat => run_shell(s, ShellCmd::NewTab, ui_font_size),
        M::NewTerminal => run_shell(s, ShellCmd::NewTerminalTab, ui_font_size),
        M::CloseTab => close_tab(s),
        M::WorkspaceFinder => run_shell(s, ShellCmd::OpenWorkspaceFinder, ui_font_size),
        M::CommandPalette => run_shell(s, ShellCmd::OpenCommandPalette, ui_font_size),
        M::FileFinder => run_shell(s, ShellCmd::OpenFinder, ui_font_size),
        M::ToggleLeft => run_shell(s, ShellCmd::ToggleLeft, ui_font_size),
        M::ToggleRight => run_shell(s, ShellCmd::ToggleRight, ui_font_size),
        M::ZoomIn => run_shell(s, ShellCmd::ZoomIn, ui_font_size),
        M::ZoomOut => run_shell(s, ShellCmd::ZoomOut, ui_font_size),
        M::ResetZoom => run_shell(s, ShellCmd::ResetZoom, ui_font_size),
        M::CloseWindow => s.act(Action::Os(OsAction::CloseWindow)),
        M::Shortcuts => s.act(Action::Os(OsAction::ShowShortcuts)),
        M::WhatsNew => s.act(Action::Os(OsAction::OpenUrl(format!(
            "{}{}",
            menu::HELP_RELEASE_URL_BASE,
            menu::release_tag_for(crate::app::VERSION)
        )))),
        M::Docs => s.act(Action::Os(OsAction::OpenUrl(menu::HELP_DOCS_URL.into()))),
        M::ReportIssue => s.act(Action::Os(OsAction::OpenUrl(menu::HELP_ISSUES_URL.into()))),
        M::DevTools => {
            s.os.devtools.get_or_insert_with(Default::default);
            tracing::info!(target: "claudette::egui", surface = "help", "opened native developer tools");
        }
        M::OpenLogs => s.act(Action::Os(OsAction::OpenLogs)),
        // Handled in `OsServices::on_menu` (they become egui input).
        M::Undo | M::Redo | M::Cut | M::Copy | M::Paste | M::SelectAll => {}
    }
}

/// Only the active composer accepts pasted files. Terminal, editor and
/// search fields always retain their normal text paste semantics.
pub fn paste_files(ctx: &egui::Context, s: &mut AppState) -> bool {
    if s.view != View::Workspace || ctx.memory(|m| m.top_modal_layer().is_some()) {
        return false;
    }
    let Some(ws) = s.selected_workspace.as_deref() else {
        return false;
    };
    if !matches!(s.pane(ws), crate::state::Pane::Chat) {
        return false;
    }
    let Some(cs) = s.active_session_id(ws) else {
        return false;
    };
    if !ctx.memory(|m| m.has_focus(crate::views::chat::editor_id(cs))) {
        return false;
    }
    #[cfg(claudette_image_bridge)]
    let cmd = {
        let Some(revision) = crate::backend::attachments::paste::revision() else {
            return false;
        };
        crate::backend::Command::PasteAttachment {
            chat_session_id: cs.to_string(),
            revision,
        }
    };
    #[cfg(not(claudette_image_bridge))]
    let cmd = {
        let Some(paths) = arboard::Clipboard::new()
            .and_then(|mut b| b.get().file_list())
            .ok()
            .filter(|p| !p.is_empty())
        else {
            return false;
        };
        crate::backend::Command::AttachPaths {
            chat_session_id: cs.to_string(),
            paths,
        }
    };
    s.send(cmd);
    true
}

/// The egui events an Edit item feeds the focused widget.
pub fn edit_events(
    input: menu::EditInput,
    clipboard: impl FnOnce() -> Option<String>,
) -> Vec<egui::Event> {
    match input {
        menu::EditInput::Copy => vec![egui::Event::Copy],
        menu::EditInput::Cut => vec![egui::Event::Cut],
        menu::EditInput::Paste => clipboard()
            .filter(|t| !t.is_empty())
            .map(egui::Event::Paste)
            .into_iter()
            .collect(),
        menu::EditInput::Key(b) => crate::keymap::parse(b)
            .map(|c| crate::keymap::key_event(&c))
            .into_iter()
            .collect(),
    }
}

/// What a tray click does to the UI state; `true` when the window should
/// come forward.
pub fn run_tray(s: &mut AppState, click: tray::TrayClick) -> bool {
    use tray::TrayClick as C;
    match click {
        C::Workspace(id) => {
            if s.workspace(&id).is_some() {
                // `clear_workspace_attention_in`: the card stays, the badge goes.
                let seen = crate::chat_state::waiting_on(&s.agents, Some(&id));
                s.os.muted_prompts
                    .extend(seen.into_iter().map(|w| w.tool_use_id));
                s.select_workspace(&id);
            }
        }
        C::Dashboard => s.act(Action::OpenDashboard),
        C::Settings => {
            if s.view != View::Settings {
                s.act(Action::OpenSettings);
            }
        }
        C::Show => {
            if let Some(w) = crate::chat_state::waiting_on(&s.agents, None)
                .into_iter()
                .find(|w| !s.os.muted_prompts.contains(&w.tool_use_id))
            {
                s.act(Action::JumpToPrompt {
                    workspace_id: w.workspace_id,
                    chat_session_id: w.chat_session_id,
                });
            }
        }
        C::Quit => {
            s.act(Action::Os(OsAction::Quit));
            // Do not flash a hidden window on unguarded Tray Quit; `OsAction::Quit`
            // brings the window forward itself if confirmation is needed.
            return false;
        }
    }
    true
}

/// Answer one IPC call on the UI thread.
pub fn run_ipc(s: &mut AppState, call: ipc::UiCall) -> Result<serde_json::Value, String> {
    use serde_json::json;
    match call {
        ipc::UiCall::SelectWorkspace { workspace_id } => {
            if s.workspace(&workspace_id).is_none() {
                return Err(format!("Workspace not found: {workspace_id}"));
            }
            s.select_workspace(&workspace_id);
            Ok(json!({ "ok": true, "workspace_id": workspace_id }))
        }
        ipc::UiCall::SendMessage {
            workspace_id,
            from_agent,
            send,
            send_ack_id,
        } => {
            if send.content.trim().is_empty() && send.attachments.is_empty() {
                return Err("missing content".into());
            }
            // The session's persisted model / backend / permission level,
            // never the composer's live toggles (`ipc_send::options`).
            let options = ipc_send::options(&s.settings, &send);
            let mut cli = ipc_send::cli(&send);
            let ipc_send::SendParams {
                chat_session_id,
                content,
                attachments,
                ..
            } = *send;
            let busy = s.session_running(&chat_session_id)
                || s.agents.prompts.contains_key(&chat_session_id);
            if busy {
                // Queued IPC/remote sends cancel their immediate ack, but
                // keep `cli.unattended = true` so they stay unwatched when
                // drained later.
                cli.send_ack_id = None;
                s.composer(&chat_session_id).queue.push_with(
                    content,
                    options,
                    attachments,
                    from_agent,
                    cli,
                );
                Ok(json!({ "ok": true, "queued": true }))
            } else {
                cli.send_ack_id = send_ack_id;
                s.dispatch_with(
                    &workspace_id,
                    &chat_session_id,
                    content,
                    options,
                    attachments,
                    from_agent,
                    cli,
                    None,
                );
                Ok(json!({ "ok": true, "queued": false, "dispatched": true }))
            }
        }
        ipc::UiCall::StopAgent {
            chat_session_id,
            from_agent,
        } => {
            if let Some(l) = s.live.get_mut(&chat_session_id) {
                l.stopping = true;
                s.send(Command::StopTurn {
                    chat_session_id,
                    from_agent,
                });
            }
            Ok(json!({ "ok": true }))
        }
        ipc::UiCall::OpenSettings { section } => {
            let section = section.unwrap_or_else(|| s.settings_ui.section.clone());
            crate::views::settings::open_at(s, &section);
            Ok(json!({ "ok": true, "section": s.settings_ui.section }))
        }
    }
}

/// The notification an incoming backend event calls for, judged against
/// the state *before* the event is applied: a new prompt (not one already
/// shown), or a finished turn that is not waiting on the user and was not
/// stopped by them.
pub fn notification_for(ev: &Event, s: &AppState) -> Option<(Kind, Option<String>)> {
    match ev {
        Event::Prompt {
            workspace_id,
            chat_session_id,
            prompt,
        } => {
            let seen = s
                .agents
                .prompts
                .get(chat_session_id)
                .is_some_and(|l| l.iter().any(|p| p.info.tool_use_id == prompt.tool_use_id));
            if seen
                || crate::backend::factory::live::notifications::suppress_session_event(
                    chat_session_id,
                    None,
                )
            {
                return None;
            }
            Some({
                let kind = if prompt.kind == PromptKind::Plan {
                    Kind::Plan
                } else {
                    Kind::Ask
                };
                (kind, Some(workspace_id.clone()))
            })
        }
        Event::Turn {
            chat_session_id,
            update: TurnUpdate::Finished { error, .. },
        } => {
            let live = s.live.get(chat_session_id)?;
            let waiting = s
                .agents
                .prompts
                .get(chat_session_id)
                .is_some_and(|p| !p.is_empty());
            if live.stopping
                || waiting
                || crate::backend::factory::live::notifications::suppress_session_event(
                    chat_session_id,
                    Some(error.is_some()),
                )
            {
                return None;
            }
            let kind = if error.is_some() {
                Kind::Error
            } else {
                Kind::Finished
            };
            Some((kind, Some(live.workspace_id.clone())))
        }
        Event::Notify(k) => Some((*k, None)),
        Event::FactoryNotify {
            kind, workspace_id, ..
        } => Some((*kind, workspace_id.clone())),
        _ => None,
    }
}

/// A factory owner notification's own banner text (`None`: the stock one).
fn custom_banner(ev: &Event) -> Option<notifications::Banner> {
    match ev {
        Event::FactoryNotify { title, body, .. } if !body.is_empty() => {
            Some(notifications::Banner {
                title: title.clone(),
                body: body.clone(),
            })
        }
        _ => None,
    }
}

/// [`fire`] with the banner text replaced (when a banner shows at all).
pub fn fire_with(
    s: &mut AppState,
    kind: Kind,
    workspace_id: Option<&str>,
    focused: bool,
    banner: Option<notifications::Banner>,
) {
    if let Some((mut plan, settings)) = record(s, kind, workspace_id, focused) {
        if plan.banner.is_some() && banner.is_some() {
            plan.banner = banner;
        }
        // `--no-background` / a second instance on this data dir: record
        // only (the debug driver and tests still see the plan).
        if !cfg!(test) && background::enabled() {
            notifications::execute(plan, &settings);
        }
    }
}

/// Plan, record and run one notification.
#[cfg(test)]
pub fn fire(s: &mut AppState, kind: Kind, workspace_id: Option<&str>, focused: bool) {
    fire_with(s, kind, workspace_id, focused, None);
}

/// Plan and record a notification (the debug driver stops here).
pub fn record(
    s: &mut AppState,
    kind: Kind,
    workspace_id: Option<&str>,
    focused: bool,
) -> Option<(
    notifications::Plan,
    std::collections::HashMap<String, String>,
)> {
    let ws = workspace_id.and_then(|id| s.workspace(id));
    let repo = ws.and_then(|w| s.repo(&w.repository_id));
    let base = ws.and_then(|w| s.base_branches.get(&w.repository_id).map(String::as_str));
    let plan = notifications::plan(
        &s.settings,
        &notifications::Trigger {
            kind,
            workspace_id,
            workspace: ws,
            repo,
            base_branch: base,
            asking: !s.repo_defaults_known,
            focused,
        },
    );
    let notice = Notice {
        kind,
        workspace_id: workspace_id.map(str::to_string),
        banner: plan.banner.is_some(),
        sound: match &plan.sound {
            notifications::Sound::None => "None".into(),
            notifications::Sound::System { name, .. } => name.clone(),
            notifications::Sound::Cesp { event } => format!("openpeon:{event}"),
        },
        command: plan.command.is_some(),
    };
    if s.os.notices.len() == 32 {
        s.os.notices.pop_front();
    }
    s.os.notices.push_back(notice);
    let quiet =
        plan.banner.is_none() && plan.command.is_none() && plan.sound == notifications::Sound::None;
    (!quiet).then(|| (plan, s.settings.clone()))
}

/// Native handles and channels, owned by the app.
pub struct OsServices {
    chan: OsChannel,
    rx: Receiver<OsEvent>,
    opts: OsOptions,
    #[cfg(target_os = "macos")]
    menu: Option<(menu::NativeMenu, u64)>,
    #[cfg(any(target_os = "macos", windows))]
    tray: Option<tray::NativeTray>,
    #[cfg(any(target_os = "macos", windows))]
    tray_failed: bool,
    #[cfg(target_os = "linux")]
    tray: Option<tray_sni::NativeTray>,
    ipc: Option<ipc::IpcServer>,
    snapshot: Arc<Mutex<ipc::LiveSnapshot>>,
    inject: Vec<egui::Event>,
    pending: Vec<(Kind, Option<String>, Option<notifications::Banner>)>,
}

impl OsServices {
    pub fn start(ctx: &egui::Context, backend: &Backend, opts: OsOptions) -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        let chan = OsChannel {
            tx,
            ctx: ctx.clone(),
        };
        #[cfg(any(target_os = "macos", windows))]
        {
            let c = chan.clone();
            tray_icon::menu::MenuEvent::set_event_handler(Some(
                move |e: tray_icon::menu::MenuEvent| {
                    c.send(OsEvent::Menu {
                        id: e.id.0,
                        from_key: menu::fired_from_key(),
                    });
                },
            ));
        }
        let mut me = Self {
            chan,
            rx,
            opts,
            #[cfg(target_os = "macos")]
            menu: None,
            #[cfg(any(target_os = "macos", windows))]
            tray: None,
            #[cfg(any(target_os = "macos", windows))]
            tray_failed: false,
            #[cfg(target_os = "linux")]
            tray: None,
            ipc: None,
            snapshot: Arc::default(),
            inject: Vec::new(),
            pending: Vec::new(),
        };
        // Paired remote devices reach the same router as the CLI.
        crate::backend::remote::host::set_ui_bridge(me.snapshot.clone(), me.ui_sink());
        me.start_ipc(backend);
        me
    }

    fn ui_sink(&self) -> ipc::UiSink {
        let chan = self.chan.clone();
        Arc::new(move |r| chan.send(OsEvent::Ipc(r)))
    }

    fn start_ipc(&mut self, backend: &Backend) {
        if !self.opts.ipc {
            tracing::info!(target: "claudette::egui", "CLI IPC disabled (--no-ipc)");
            return;
        }
        let Some(rt) = backend.handle() else { return };
        let shared = ipc::shared_info_path();
        let discovery =
            match ipc::resolve_discovery(self.opts.isolated, &self.opts.data_dir, &shared) {
                Ok(d) => d,
                Err(pid) => {
                    tracing::warn!(
                        target: "claudette::egui",
                        pid,
                        "another instance already serves the CLI for this data dir; IPC disabled"
                    );
                    return;
                }
            };
        if matches!(discovery, ipc::Discovery::Isolated(_)) && !self.opts.isolated {
            tracing::info!(
                target: "claudette::egui",
                "another Claudette owns the CLI discovery file; advertising in the data dir only"
            );
        }
        let sink = self.ui_sink();
        let advertised = discovery.path().to_path_buf();
        match ipc::IpcServer::start(
            &rt,
            (backend.worker(), self.snapshot.clone(), sink),
            discovery,
        ) {
            Ok(s) => {
                claudette::agent::set_app_info(advertised);
                self.ipc = Some(s);
            }
            Err(e) => {
                tracing::warn!(target: "claudette::egui", error = %e, "CLI IPC server failed to start")
            }
        }
    }

    /// Note the notification an event calls for (before it is applied).
    pub fn observe(&mut self, ev: &Event, s: &mut AppState) {
        // A paired machine notifies on its own.
        if let Event::Prompt {
            chat_session_id, ..
        }
        | Event::Turn {
            chat_session_id, ..
        } = ev
            && crate::backend::remote::ids::is_remote(chat_session_id)
        {
            return;
        }
        // The lead answers these (`should_suppress_tray_attention`).
        if let Event::Prompt {
            chat_session_id,
            prompt,
            ..
        } = ev
            && crate::backend::factory::live::notifications::suppress_session_event(
                chat_session_id,
                None,
            )
        {
            s.os.muted_prompts.insert(prompt.tool_use_id.clone());
        }
        if let Some((kind, ws)) = notification_for(ev, s) {
            self.pending.push((kind, ws, custom_banner(ev)));
        }
    }

    /// Chords to re-inject into this frame's input (`App::raw_input_hook`).
    pub fn raw_input_hook(&mut self, raw: &mut egui::RawInput) {
        raw.events.append(&mut self.inject);
    }

    /// Bring the window back (dock reopen, tray Show).
    pub fn show(ctx: &egui::Context) {
        Self::focus(ctx);
    }

    fn focus(ctx: &egui::Context) {
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
    }

    fn on_menu(
        &mut self,
        ctx: &egui::Context,
        s: &mut AppState,
        id: &str,
        from_key: bool,
        ui_font: f32,
    ) {
        if id.starts_with(tray::ID_PREFIX) {
            if let Some(click) = tray::parse_click(id)
                && run_tray(s, click)
            {
                Self::focus(ctx);
            }
            return;
        }
        let Some(cmd) = id
            .starts_with(menu::ID_PREFIX)
            .then(|| menu::MenuCmd::from_id(id))
            .flatten()
        else {
            return;
        };
        if let Some(input) = cmd.edit_input() {
            if matches!(input, menu::EditInput::Paste) && paste_files(ctx, s) {
                ctx.request_repaint();
                return;
            }
            self.inject.extend(edit_events(input, menu::clipboard_text));
            ctx.request_repaint();
            return;
        }
        if from_key && menu::reinjects(cmd) {
            let spec = menu::spec(&s.os.keymap);
            if let Some((_, b)) = menu::accelerators(&spec)
                .into_iter()
                .find(|(c, _)| *c == cmd)
                && let Some(chord) = crate::keymap::parse(&b)
            {
                self.inject.push(crate::keymap::key_event(&chord));
                s.os.reinjected.push(b);
                ctx.request_repaint();
                return;
            }
        }
        if matches!(
            cmd,
            menu::MenuCmd::Settings
                | menu::MenuCmd::Shortcuts
                | menu::MenuCmd::NewWorkspace
                | menu::MenuCmd::NewChat
                | menu::MenuCmd::NewTerminal
                | menu::MenuCmd::WorkspaceFinder
                | menu::MenuCmd::CommandPalette
                | menu::MenuCmd::FileFinder
        ) {
            Self::focus(ctx);
        }
        run_menu(s, cmd, ui_font);
    }

    /// Once per pass (visible or not): keymap, native events, IPC calls,
    /// notifications, menu / tray refresh, and commands queued by any of
    /// them.
    pub fn pump(&mut self, ctx: &egui::Context, s: &mut AppState, backend: &Backend, ui_font: f32) {
        s.os.refresh_keymap(&s.settings);
        let events: Vec<OsEvent> = self.rx.try_iter().collect();
        for e in events {
            match e {
                OsEvent::Menu { id, from_key } => self.on_menu(ctx, s, &id, from_key, ui_font),
                OsEvent::Ipc(req) => {
                    if req.reply.is_closed() {
                        continue;
                    }
                    let r = run_ipc(s, req.call);
                    let _ = req.reply.send(r);
                }
            }
        }
        for (id, from_key) in std::mem::take(&mut s.os.inbox) {
            self.on_menu(ctx, s, &id, from_key, ui_font);
        }
        let focused = ctx.input(|i| i.focused);
        for (kind, ws, banner) in std::mem::take(&mut self.pending) {
            fire_with(s, kind, ws.as_deref(), focused, banner);
        }
        self.refresh_native(s, backend);
        self.publish(s, backend);
        for cmd in std::mem::take(&mut s.outbox) {
            backend.send(cmd);
        }
    }

    fn refresh_native(&mut self, s: &mut AppState, _backend: &Backend) {
        #[cfg(target_os = "macos")]
        {
            let gen_now = s.os.keymap_gen;
            match &mut self.menu {
                Some((_, g)) if *g == gen_now => {}
                Some((m, g)) => {
                    m.update(&menu::spec(&s.os.keymap));
                    *g = gen_now;
                }
                None => match menu::NativeMenu::install(&menu::spec(&s.os.keymap)) {
                    Ok(m) => {
                        self.menu = Some((m, gen_now));
                        s.os.menu_installed = true;
                    }
                    Err(e) => {
                        tracing::warn!(target: "claudette::egui", error = %e, "native menu failed");
                    }
                },
            }
        }
        if !s.hydrated {
            return;
        }
        let model = tray::model(s);
        #[cfg(any(target_os = "macos", windows))]
        {
            let want = tray::enabled(s);
            if !want {
                self.tray = None;
                s.os.tray_installed = false;
            } else if let Some(t) = &mut self.tray {
                t.update(&model);
            } else if !self.tray_failed {
                match tray::NativeTray::new(&model) {
                    Ok(t) => {
                        self.tray = Some(t);
                        s.os.tray_installed = true;
                    }
                    Err(e) => {
                        // No status-bar host (headless session): carry on.
                        self.tray_failed = true;
                        tracing::warn!(target: "claudette::egui", error = %e, "system tray unavailable");
                    }
                }
            }
        }
        #[cfg(target_os = "linux")]
        {
            if !tray::enabled(s) {
                self.tray = None;
            } else if let Some(t) = &mut self.tray {
                t.update(&model);
            } else if let Some(runtime) = _backend.handle() {
                let chan = self.chan.clone();
                let click = Arc::new(move |id| {
                    chan.send(OsEvent::Menu {
                        id,
                        from_key: false,
                    });
                });
                self.tray = Some(tray_sni::NativeTray::new(&model, &runtime, click));
            }
            s.os.tray_installed = self.tray.as_ref().is_some_and(|t| t.online());
        }
        s.os.tray = Some(model);
    }

    /// Share live state with the IPC server.
    fn publish(&mut self, s: &mut AppState, backend: &Backend) {
        let snap = ipc::LiveSnapshot {
            hydrated: s.hydrated,
            selected_workspace: s.selected_workspace.clone(),
            running: s.live.keys().cloned().collect(),
            attention: s
                .agents
                .prompts
                .iter()
                .filter(|(cs, l)| !l.is_empty() && !backend.is_attention_cleared(cs))
                .map(|(cs, l)| {
                    (
                        cs.clone(),
                        l.iter().all(|p| p.info.kind == PromptKind::Plan),
                    )
                })
                .collect(),
        };
        if let Ok(mut cur) = self.snapshot.lock()
            && *cur != snap
        {
            *cur = snap;
        }
        if s.os.ipc.is_none()
            && let Some(srv) = &self.ipc
        {
            s.os.ipc = Some(IpcStatus {
                socket: srv.socket.clone(),
                discovery: srv.discovery.path().to_path_buf(),
                isolated: matches!(srv.discovery, ipc::Discovery::Isolated(_)),
            });
        }
    }
}

/// Apply an [`OsAction`] (needs the egui context for viewport commands).
pub fn apply(ctx: &egui::Context, s: &mut AppState, a: OsAction) {
    match a {
        OsAction::ShowShortcuts => {
            s.os.shortcuts = Some(ShortcutsModal {
                search: String::new(),
                focus: true,
            });
        }
        OsAction::CloseShortcuts => s.os.shortcuts = None,
        OsAction::Share(path) => share::show(&path),
        // Ask first while agents run or editor buffers are unsaved
        // (`guards::quit_confirm`; the window's close button asks the same).
        // An explicit Quit (⌘Q, the tray, the menu): with nothing to guard
        // it is confirmed at once, so macOS closes instead of hiding.
        OsAction::Quit => match crate::guards::quit_confirm(s) {
            None => {
                s.guards.quit_confirmed = true;
                reopen::allow_terminate();
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            Some(c) => {
                OsServices::focus(ctx);
                s.confirm = Some(c);
            }
        },
        OsAction::QuitConfirmed => {
            s.guards.quit_confirmed = true;
            reopen::allow_terminate();
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        OsAction::CloseWindow => ctx.send_viewport_cmd(ViewportCommand::Close),
        OsAction::OpenLogs => {
            let dir = claudette::logging::log_dir()
                .map(std::path::Path::to_path_buf)
                .or_else(|| std::env::var_os("CLAUDETTE_LOG_DIR").map(PathBuf::from))
                .unwrap_or_else(|| claudette::path::claudette_home().join("logs"));
            if let Err(e) = std::fs::create_dir_all(&dir) {
                s.toasts.push(
                    ToastKind::Error,
                    format!("Cannot open {}: {e}", dir.display()),
                );
                return;
            }
            s.send(Command::OpenPath {
                path: dir.to_string_lossy().into_owned(),
            });
        }
        OsAction::OpenUrl(url) => s.act(Action::OpenUrl(url)),
    }
}

#[cfg(test)]
#[path = "os_tests.rs"]
mod tests;
