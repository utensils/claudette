//! The eframe application: drains backend events, routes keyboard
//! shortcuts, lays out the three panes, draws overlays, and applies the
//! actions views produced during the frame.

use std::path::PathBuf;
use std::sync::Arc;

use egui::{Area, Frame, Id, Order, Panel, Stroke, Ui, pos2};

use crate::backend::{Backend, Command, Event, ToastKind};
use crate::same_frame::{self, Pass, Waits};
use crate::state::{Action, AppState, PaletteState, Pane, View};
use crate::theme::{
    self, Appearance, ThemeMode, ThemeRegistry, ThemeTokens, clamp_ui_font_size, fonts, visuals,
};
use crate::ui::panel_header::Chrome;
use crate::view_state;
use crate::views::{self, Cx};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub struct ClaudetteApp {
    state: AppState,
    backend: Backend,
    themes: ThemeRegistry,
    appearance: Appearance,
    tokens: Arc<ThemeTokens>,
    applied: Option<(String, f32)>,
    mac_overlay: bool,
    /// A sidebar resize drag is in progress (persist on release).
    resizing: bool,
    responsive: crate::responsive::Responsive,
    /// `~/.claudette/themes/` has been read (stored theme ids can resolve).
    user_themes_loaded: bool,
    /// A widget held the keyboard at the end of the last frame; egui drops
    /// that focus on Escape before anything here can ask.
    focus_held: bool,
    automation: crate::debug_server::Automation,
    /// Menu bar, tray, notifications and the CLI IPC server.
    os: crate::os::OsServices,
    /// Makes trackpad scroll deltas land 1:1 in their frame (`scroll_input`).
    trackpad: crate::scroll_input::TrackpadScroll,
    /// Caps repaint-loop frames at the display rate (`frame_pacing`).
    pacer: crate::frame_pacing::FramePacer,
    /// Redraws only what changed (`repaint`).
    #[cfg(not(target_os = "macos"))]
    repainter: crate::repaint::Repainter,
    /// Leaves out frames that look like the last one (`repaint`).
    #[cfg(target_os = "macos")]
    unchanged: crate::repaint::Unchanged,
    #[cfg(target_os = "macos")]
    left_frame: bool,
    /// OS clipboard and link opening (`os::clipboard`).
    clipboard: crate::os::clipboard::Clipboard,
    /// Debounced `window:main` geometry saves (`window_state`).
    window: crate::window_state::Tracker,
    /// For the synchronous geometry write as the window closes.
    db_path: PathBuf,
    /// The view the last frame ended on (`workspace_cache::trim_on_dashboard`).
    last_view: crate::state::View,
    /// Reads the current frame may wait for (`same_frame`).
    waits: Waits,
    deadline: same_frame::Deadline,
    /// The first frame has begun.
    opened: bool,
}

impl ClaudetteApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        looks: crate::early::Looks,
        db_path: PathBuf,
        debug_port: Option<u16>,
        launched: std::time::Instant,
        os_options: crate::os::OsOptions,
    ) -> std::io::Result<Self> {
        let ctx = &cc.egui_ctx;
        let (fonts, themes) = looks.get();
        ctx.set_fonts(fonts);
        theme::script_fonts::install(ctx);
        crate::ui::bidi::install(ctx);
        theme::script_fonts::prewarm(ctx);
        theme::fields::install(ctx);
        #[cfg(claudette_glyph_bridge)]
        crate::theme::glyph::install(ctx);
        // Our own ⌘= / ⌘- / ⌘⇧0 drive `ui_font_size` (persisted) instead.
        ctx.options_mut(|o| {
            o.zoom_with_keyboard = false;
            o.max_passes = same_frame::PASSES;
        });
        let automation =
            crate::debug_server::Automation::new(debug_port, ctx, db_path.clone(), launched);
        crate::webview::init(db_path.clone());
        let backend = Backend::start(db_path.clone(), ctx.clone())?;
        let os = crate::os::OsServices::start(ctx, &backend, os_options);
        crate::os::reopen::install(ctx);
        crate::os::toast::install(ctx);
        let mut waits = Waits::default();
        waits.asked(&Command::Hydrate);
        backend.send(Command::Hydrate);
        backend.send(Command::Settings(
            crate::backend::settings::SettingsCmd::LoadGrammars,
        ));
        backend.send(Command::Settings(
            crate::backend::settings::SettingsCmd::LoadUserThemes,
        ));
        let tokens = themes.get(theme::DEFAULT_DARK);
        let mut state = AppState::default();
        state.terminals.ctx = Some(ctx.clone());
        Ok(Self {
            state,
            backend,
            themes,
            appearance: Appearance::default(),
            tokens,
            applied: None,
            mac_overlay: cfg!(target_os = "macos"),
            resizing: false,
            responsive: crate::responsive::Responsive::default(),
            user_themes_loaded: false,
            focus_held: false,
            automation,
            os,
            trackpad: crate::scroll_input::TrackpadScroll::default(),
            pacer: crate::frame_pacing::FramePacer::default(),
            #[cfg(not(target_os = "macos"))]
            repainter: crate::repaint::Repainter::default(),
            #[cfg(target_os = "macos")]
            unchanged: Default::default(),
            #[cfg(target_os = "macos")]
            left_frame: false,
            clipboard: Default::default(),
            window: Default::default(),
            db_path,
            last_view: crate::state::View::Dashboard,
            // The first frame has them, unless the disk is slow.
            waits,
            deadline: Default::default(),
            opened: false,
        })
    }

    /// Close interception and window geometry, every pass.
    fn window_lifecycle(&mut self, ctx: &egui::Context) {
        use crate::window_state::KEY;
        if ctx.input(|i| i.viewport().close_requested())
            && crate::guards::on_close_requested(ctx, &mut self.state)
        {
            // The window is going: write the pending geometry now rather
            // than through the backend queue, which may not drain.
            let existing = self.state.settings.get(KEY).map(String::as_str);
            if let Some(json) = self.window.flush(existing) {
                let saved = claudette::db::Database::open(&self.db_path)
                    .and_then(|db| db.set_app_setting(KEY, &json));
                if let Err(e) = saved {
                    tracing::warn!(target: "claudette::egui", error = %e, "could not save window state");
                }
            }
            return;
        }
        let observed = crate::window_state::observe(ctx);
        let existing = self.state.settings.get(KEY).map(String::as_str);
        let (json, wait) = self
            .window
            .frame(std::time::Instant::now(), observed, existing);
        if let Some(value) = json {
            self.state.settings.insert(KEY.to_string(), value.clone());
            self.backend.send(Command::SaveSetting {
                key: KEY.to_string(),
                value,
            });
        }
        if let Some(wait) = wait {
            ctx.request_repaint_after(wait);
        }
    }

    fn sync_theme(&mut self, ctx: &egui::Context) {
        let system_dark = ctx
            .system_theme()
            .map(|t| t == egui::Theme::Dark)
            .unwrap_or(true);
        let id = self
            .state
            .palette
            .as_ref()
            .and_then(|p| p.preview_theme.as_deref())
            .unwrap_or_else(|| self.appearance.effective_id(system_dark))
            .to_owned();
        let zoom = self.appearance.zoom();
        if self.applied.as_ref() == Some(&(id.clone(), zoom)) {
            return;
        }
        self.tokens = self.themes.get(&id);
        if self.mac_overlay {
            self.tokens = Arc::new(theme::mac_composited(&self.tokens));
        }
        let tokens = self.tokens.clone();
        ctx.global_style_mut(|style| visuals::apply(style, &tokens));
        crate::theme::motion::restyle(ctx);
        ctx.set_zoom_factor(zoom);
        self.applied = Some((id, zoom));
    }

    fn drain(&mut self, ctx: &egui::Context) {
        for event in self.backend.drain() {
            self.take_in(ctx, event);
        }
        // User themes (`~/.claudette/themes/`) arrived: register them, then
        // resolve the stored ids against the full list (`findTheme`).
        if let Some(user) = self.state.settings_ui.user_themes.take() {
            self.themes.set_user_themes(user);
            self.user_themes_loaded = true;
            if self.state.hydrated {
                self.appearance.resolve(&self.themes);
            }
            self.applied = None;
        }
    }

    fn take_in(&mut self, ctx: &egui::Context, event: Event) {
        self.waits.answered(&event);
        if let Event::WorktreeFileChanged { workspace_id, path } = &event
            && let Some(root) = self
                .state
                .workspace(workspace_id)
                .and_then(|w| w.worktree_path.as_deref())
        {
            crate::ui::blocks::loader::invalidate(ctx, root, path);
        }
        self.os.observe(&event, &mut self.state);
        if let Event::Hydrated(h) = &event {
            let g = |k: &str| h.settings.get(k).map(String::as_str);
            self.appearance = Appearance::from_settings(
                g("theme_mode"),
                g("theme_dark"),
                g("theme_light"),
                g("theme"),
                g("ui_font_size"),
            );
            if self.user_themes_loaded {
                self.appearance.resolve(&self.themes);
            }
            crate::i18n::set_language(g("language").unwrap_or(crate::i18n::DEFAULT_LANGUAGE));
        }
        self.state.apply_event(event);
    }

    /// App-wide shortcuts through the live keymap (`keymap.rs`), so a
    /// rebind in Settings applies on the next key press. `terminal_focused`:
    /// a terminal pane had keyboard focus last frame, so its own chords (⌘K
    /// clear, ⌘F find, ⌘D split, ⌘W close) are left for the pane.
    fn shortcuts(&mut self, ctx: &egui::Context, terminal_focused: bool, editor_focused: bool) {
        self.state.os.refresh_keymap(&self.state.settings);
        let focus = crate::keymap::Focus {
            terminal: terminal_focused,
            editor: editor_focused,
        };
        let overlay = ctx.memory(|m| m.top_modal_layer().is_some())
            || egui::Popup::is_any_open(ctx)
            || self.state.palette.is_some()
            || self.state.finder.is_some()
            || self.state.cleanup.is_some()
            || self.state.confirm.is_some()
            || self.state.missing_cli.open.is_some()
            || self.state.foreground_view() == View::Usage
            || self.state.os.shortcuts.is_some()
            || self.state.new_workspace.is_some();
        if self.state.os.devtools.is_some()
            && !overlay
            && !terminal_focused
            && !editor_focused
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.state.os.devtools = None;
        }
        crate::backend::voice::hotkeys::handle(
            ctx,
            &mut self.state,
            !overlay && !terminal_focused && !editor_focused,
        );
        // Settings › Keyboard is capturing a new binding: the chord is data.
        if self
            .state
            .settings_ui
            .workspace
            .keyboard
            .rebinding
            .is_some()
        {
            return;
        }
        // Dismissing a popover must never also stop a running turn.
        if egui::Popup::is_any_open(ctx) && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            return;
        }
        let held = if editor_focused {
            crate::escape::editor_holds(&self.state)
        } else {
            self.focus_held
        };
        crate::escape::handle(ctx, &mut self.state, overlay || terminal_focused || held);
        let chat = self
            .state
            .selected_workspace
            .as_deref()
            .filter(|ws| {
                !overlay
                    && !terminal_focused
                    && !editor_focused
                    && self.state.view == crate::state::View::Workspace
                    && matches!(self.state.pane(ws), crate::state::Pane::Chat)
            })
            .and_then(|ws| self.state.active_session_id(ws));
        // Plan mode toggles from a file, diff or terminal view too, on the
        // workspace's active chat.
        let can_plan = self
            .state
            .selected_workspace
            .as_deref()
            .filter(|_| {
                !overlay
                    && !terminal_focused
                    && !editor_focused
                    && self.state.view == crate::state::View::Workspace
            })
            .and_then(|ws| self.state.active_session_id(ws))
            .is_some_and(|cs| {
                ctx.memory(|m| m.focused().is_none() || m.has_focus(views::chat::editor_id(cs)))
            });
        let cmds = ctx.input_mut(|i| {
            crate::keymap::take_enabled(i, &self.state.os.keymap, focus, |cmd| match cmd {
                _ if overlay || self.state.view == View::Settings => {
                    crate::keymap::allowed_over_overlay(
                        cmd,
                        self.state
                            .palette
                            .as_ref()
                            .is_some_and(|p| !p.workspace_search)
                            || self.state.finder.is_some(),
                    )
                }
                crate::keymap::ShellCmd::FindChat => chat.is_some(),
                crate::keymap::ShellCmd::TogglePlan => can_plan,
                _ => true,
            })
        });
        for cmd in cmds {
            views::chat::refocus_after(ctx, &self.state, &cmd);
            crate::os::run_shell(&mut self.state, cmd, self.appearance.ui_font_size);
        }
    }

    fn save(&mut self, key: &str, value: String) {
        self.state.set_setting(key, value);
    }

    fn apply_actions(&mut self, ctx: &egui::Context) {
        // Rich block buttons (Choose, Open in editor, Accept in reply).
        for intent in crate::ui::blocks::take_intents(ctx) {
            crate::documents_state::apply_block_intent(&mut self.state, intent);
        }
        views::chat::doc_card::drain(&mut self.state, ctx);
        views::chat::proposal_card::drain(&mut self.state, ctx);
        // Document pills in sent messages.
        for (id, number) in views::documents::refs::take_open_requests(ctx) {
            crate::documents_state::apply(
                &mut self.state,
                crate::documents_state::DocsAction::Open {
                    id,
                    number,
                    prefer_pane: true,
                },
            );
        }
        let actions = std::mem::take(&mut self.state.actions);
        for action in actions {
            self.apply(ctx, action);
        }
        crate::workspace_tabs::sync_selection(&mut self.state);
        let panels = self.responsive.wanted(&self.state);
        let dragging = ctx.input(|i| i.pointer.any_down());
        crate::view_state::saved::sync(&mut self.state, panels, dragging);
        self.backend.sync_file_watches(&self.state);
        self.backend.sync_language(ctx, &mut self.state);
        self.send();
    }

    fn send(&mut self) {
        for cmd in std::mem::take(&mut self.state.outbox) {
            self.waits.asked(&cmd);
            self.backend.send(cmd);
        }
    }

    /// Wait a moment for the reads that were asked for. True if any answer
    /// came.
    fn wait(&mut self, ctx: &egui::Context, limit: std::time::Duration) -> bool {
        let mut read = false;
        if !self.waits.done() {
            let deadline = self.deadline.of(ctx.cumulative_frame_nr(), limit);
            same_frame::until(deadline, |left| {
                let Some(event) = self.backend.next(left) else {
                    return false;
                };
                self.take_in(ctx, event);
                // A list of chats asks for the messages of the one that shows.
                self.send();
                read = true;
                !self.waits.done()
            });
        }
        self.waits = Waits::default();
        read
    }

    fn apply(&mut self, ctx: &egui::Context, action: Action) {
        let s = &mut self.state;
        match action {
            Action::Explorer(intent) => crate::explorer::apply(s, intent),
            Action::OpenDashboard => {
                s.sidebar.project = None;
                s.view = View::Dashboard;
                s.selected_workspace = None;
                s.send(Command::RefreshMetrics {
                    range: Some(s.metrics_range),
                });
            }
            Action::OpenSettings => {
                if s.view == View::Settings {
                    views::settings::close(s);
                } else {
                    let section = s.settings_ui.section.clone();
                    views::settings::open_at(s, &section);
                }
            }
            Action::SelectWorkspace(id) => s.select_workspace(&id),
            Action::SelectSession {
                workspace_id,
                chat_session_id,
            } => {
                s.opening_session = None;
                s.active_session
                    .insert(workspace_id.clone(), chat_session_id.clone());
                s.panes.insert(workspace_id, Pane::Chat);
                s.ensure_transcript(&chat_session_id);
            }
            Action::NewSession(ws) => s.send(Command::CreateSession {
                workspace_id: ws,
                launch: None,
            }),
            Action::CloseSession {
                workspace_id,
                chat_session_id,
            } => {
                crate::workspace_tabs::CloseTabs::new(
                    &workspace_id,
                    vec![crate::workspace_tabs::Tab::Session {
                        session_id: chat_session_id,
                    }],
                )
                .apply(s);
            }
            Action::CloseTabs(close) => close.apply(s),
            Action::LoadOlder {
                chat_session_id,
                before,
            } => s.send(Command::LoadMessages {
                chat_session_id,
                before_message_id: Some(before),
            }),
            Action::Send {
                workspace_id,
                chat_session_id,
            } => {
                s.start_turn(&workspace_id, &chat_session_id);
            }
            Action::ClearConversation(req) => s.send(Command::Slash(
                crate::backend::chat_ops::slash::Job::Clear(req),
            )),
            Action::ResetSession(cs) => s.send(Command::ResetSession(cs)),
            Action::Stop(cs) => {
                s.composer(&cs).queue.paused = true;
                if let Some(l) = s.live.get_mut(&cs) {
                    l.stopping = true;
                }
                s.send(Command::StopTurn {
                    chat_session_id: cs,
                    from_agent: false,
                });
            }
            Action::OpenFile { workspace_id, path } => {
                s.finder = None;
                if let Some(worktree) = s
                    .workspace(&workspace_id)
                    .and_then(|w| w.worktree_path.clone())
                {
                    s.open_file_tab(&workspace_id, &path);
                    s.panes
                        .insert(workspace_id.clone(), Pane::File { path: path.clone() });
                    crate::editor::open(s, &workspace_id, &path, worktree);
                }
            }
            Action::OpenFileAt {
                workspace_id,
                path,
                jump,
            } => {
                s.act(Action::OpenFile {
                    workspace_id: workspace_id.clone(),
                    path: path.clone(),
                });
                let key = crate::editor::key(&workspace_id, &path);
                let doc = s
                    .docs
                    .entry(key)
                    .or_insert_with(|| crate::editor::Doc::new(&workspace_id, &path));
                doc.jump(jump);
            }
            Action::PressDiff {
                workspace_id,
                file,
                layer,
            } => {
                let source = crate::backend::DiffSource::Worktree { layer };
                crate::diff_ahead::ask(s, &workspace_id, file, source);
            }
            Action::OpenDiff {
                workspace_id,
                file,
                layer,
            } => views::review::open_diff(s, &workspace_id, file, layer),
            Action::GitFileOp {
                workspace_id,
                path,
                op,
                confirmed,
            } => views::review::git_file_op(s, &workspace_id, &path, op, confirmed),
            Action::GitGroup {
                workspace_id,
                paths,
                op,
                confirmed,
            } => views::review::git_group_op(s, &workspace_id, paths, op, confirmed),
            Action::OpenCommit {
                workspace_id,
                file,
                hash,
            } => views::review::open_commit(s, &workspace_id, file, hash),
            Action::LoadCheckpoints(ws) => views::review::load_checkpoints(s, &ws),
            Action::OpenCheckpoint {
                workspace_id,
                checkpoint,
            } => views::review::open_checkpoint(s, &workspace_id, checkpoint),
            Action::OpenCheckpointDiff {
                workspace_id,
                checkpoint_id,
                turn,
                file,
            } => views::review::open_checkpoint_diff(s, &workspace_id, &checkpoint_id, turn, file),
            Action::RestoreCheckpoint {
                workspace_id,
                checkpoint_id,
                turn,
                chat_session_id,
                confirmed,
            } => views::review::restore_checkpoint(
                s,
                &workspace_id,
                &checkpoint_id,
                turn,
                chat_session_id,
                confirmed,
            ),
            Action::DiscardFileTab { workspace_id, path } => {
                s.docs.remove(&crate::editor::key(&workspace_id, &path));
                s.close_file_tab(&workspace_id, &path);
            }
            Action::ClosePane(ws) => {
                if let Some(tab) = crate::workspace_tabs::current_diff(s, &ws) {
                    crate::workspace_tabs::close_diff(s, &ws, &tab);
                }
                s.panes.remove(&ws);
            }
            Action::RestoreWorkspace(id) => s.request_restore(id),
            Action::ShowNewWorkspace(repo_id) => {
                if s.repos.is_empty() {
                    s.toasts.push(ToastKind::Info, "Add a repository first.");
                } else {
                    views::new_workspace::begin(s, repo_id);
                }
            }
            Action::CreateWorkspace {
                repo_id,
                name,
                input_values,
            } => s.send(Command::CreateWorkspace {
                repo_id,
                name,
                input_values,
            }),
            Action::ToggleLeft => s.left_open = !s.left_open,
            Action::ToggleRight => s.right_open = !s.right_open,
            Action::StartReview(request) => views::project::inputs_answered(s, *request),
            Action::OpenPalette | Action::OpenWorkspaceFinder => {
                s.finder = None;
                s.palette = Some(PaletteState {
                    workspace_search: matches!(action, Action::OpenWorkspaceFinder),
                    just_opened: true,
                    ..PaletteState::default()
                });
            }
            Action::OpenFinder => {
                if let Some(ws) = s.selected_workspace.clone() {
                    views::palette::refresh_files(s, &ws);
                    s.palette = None;
                    s.finder = Some(PaletteState {
                        just_opened: true,
                        ..PaletteState::default()
                    });
                } else {
                    s.toasts
                        .push(ToastKind::Info, "Open a workspace to search its files.");
                }
            }
            Action::SetThemeSlot { dark, id } => {
                if dark {
                    self.appearance.dark_id = id.clone();
                    self.save("theme_dark", id);
                } else {
                    self.appearance.light_id = id.clone();
                    self.save("theme_light", id);
                }
            }
            Action::SetTheme(id) => {
                let Some(meta) = self.themes.choices().into_iter().find(|c| c.id == id) else {
                    return;
                };
                if meta.dark {
                    self.appearance.dark_id = id.clone();
                    self.save("theme_dark", id);
                } else {
                    self.appearance.light_id = id.clone();
                    self.save("theme_light", id);
                }
                // Show the choice right away when the mode would hide it.
                let system_dark = ctx
                    .system_theme()
                    .map(|t| t == egui::Theme::Dark)
                    .unwrap_or(true);
                let showing_dark = self.appearance.dark_slot(system_dark);
                if showing_dark != meta.dark {
                    let mode = if meta.dark {
                        ThemeMode::Dark
                    } else {
                        ThemeMode::Light
                    };
                    self.appearance.mode = mode;
                    self.save("theme_mode", mode.as_str().to_string());
                }
            }
            Action::SetThemeMode(mode) => {
                self.appearance.mode = mode;
                self.save("theme_mode", mode.as_str().to_string());
            }
            Action::SetUiFontSize(size) => {
                let size = clamp_ui_font_size(size.round());
                if size != self.appearance.ui_font_size {
                    self.appearance.ui_font_size = size;
                    self.save("ui_font_size", format!("{size}"));
                }
            }
            Action::OpenLocalFile(file) => s.send(Command::OpenLocalFile(file)),
            Action::OpenPath(path) => s.send(Command::OpenPath { path }),
            Action::OpenUrl(url) => {
                if let Some(path) = crate::os::clipboard::normalized_url(&url) {
                    s.send(Command::OpenPath { path });
                } else {
                    s.toasts
                        .push(ToastKind::Error, "Invalid or unsupported link");
                }
            }
            Action::Copy(text) => {
                let message = s.explorer.copied_message(&text);
                ctx.copy_text(text);
                s.toasts.push(ToastKind::Success, message);
            }
            Action::Terminal(a) => crate::terminal::actions::apply(s, a),
            Action::CloseFileTab { workspace_id, path } => s.close_file_tab(&workspace_id, &path),
            Action::UsePinnedPrompt {
                workspace_id,
                chat_session_id,
                prompt,
            } => {
                let focus = !prompt.new_session && !prompt.auto_send;
                crate::chat_state::launch::pin(s, &workspace_id, &chat_session_id, prompt);
                if focus {
                    crate::views::chat::focus_end(
                        ctx,
                        &chat_session_id,
                        &s.composer(&chat_session_id).text,
                    );
                }
            }
            Action::Reply {
                chat_session_id,
                tool_use_id,
                reply,
            } => {
                if let Some(f) = s.agents.forms.get_mut(&tool_use_id) {
                    f.submitted = true;
                }
                crate::plan_replies::answering(s, &chat_session_id, &tool_use_id, &reply);
                s.send(Command::Reply {
                    chat_session_id,
                    tool_use_id,
                    reply,
                });
            }
            Action::JumpToPrompt {
                workspace_id,
                chat_session_id,
            } => {
                s.factory
                    .reveal_chat(&workspace_id, &mut s.sidebar.expanded);
                s.select_workspace(&workspace_id);
                s.active_session
                    .insert(workspace_id.clone(), chat_session_id.clone());
                s.panes.insert(workspace_id, Pane::Chat);
                s.ensure_transcript(&chat_session_id);
            }
            Action::Fork {
                workspace_id,
                chat_session_id,
            } => {
                let chat_session_id =
                    chat_session_id.or_else(|| s.active_session.get(&workspace_id).cloned());
                crate::chat_state::history::fork(s, workspace_id, chat_session_id, None);
            }
            Action::QueueSendNow {
                chat_session_id,
                id,
            } => s.send_queued(&chat_session_id, id),
            Action::QueueResume(cs) => s.dispatch_queued(&cs),
            Action::Steer {
                workspace_id,
                chat_session_id,
            } => {
                s.submit(&workspace_id, &chat_session_id, true);
            }
            Action::PickAttachments(cs) => s.send(Command::PickAttachments {
                chat_session_id: cs,
            }),
            Action::RemoveAttachment {
                chat_session_id,
                index,
            } => {
                let c = s.composer(&chat_session_id);
                if index < c.attachments.len() {
                    c.attachments.remove(index);
                }
            }
            Action::RemoveSessionDir {
                chat_session_id,
                path,
            } => {
                let worktree = s
                    .workspace_of_session(&chat_session_id)
                    .and_then(|w| w.worktree_path.clone())
                    .unwrap_or_default();
                s.send(Command::SessionDirs {
                    chat_session_id,
                    worktree,
                    op: crate::backend::DirOp::Remove(vec![path]),
                });
            }
            Action::Factory(a) => crate::factory_state::apply(s, a),
            Action::Documents(a) => crate::documents_state::apply(s, a),
            Action::SetSetting { key, value } => s.set_setting(&key, value),
            Action::Settings(a) => views::settings::apply(s, a),
            Action::Scheduler(a) => crate::scheduler_state::apply(s, a),
            Action::OpenUsage => views::usage::open(s),
            Action::OpenMetric(kind) => views::metrics_modal::open(s, kind),
            Action::Workspace(a) => crate::workspace_ops::apply(s, a),
            Action::Os(a) => crate::os::apply(ctx, s, a),
            Action::Repo(a) => crate::repo_ops::apply(s, a),
            Action::Guard(a) => crate::guards::apply(s, a),
            Action::Scm(a) => crate::scm_state::apply(s, a),
            Action::Remote(a) => views::remote::apply(s, a),
            Action::Voice(a) => crate::backend::voice::apply(s, a),
            Action::Updater(a) => crate::backend::updater::apply(s, a),
        }
    }

    fn chrome(&self) -> Chrome {
        Chrome {
            mac_overlay: self.mac_overlay,
            left_sidebar_open: self.state.left_open,
            zoom: self.appearance.zoom(),
        }
    }

    fn layout(&mut self, ui: &mut Ui) {
        let (plan, refit) = if self.state.view == View::Settings {
            (crate::responsive::Plan::default(), false)
        } else {
            self.responsive
                .prepare(&mut self.state, ui.available_width())
        };
        let t = self.tokens.clone();
        let chrome = self.chrome();
        let db_path = self.backend.db_path().to_path_buf();
        let cx = Cx {
            t: &t,
            chrome,
            themes: &self.themes,
            appearance: &self.appearance,
            db_path: &db_path,
            version: VERSION,
        };
        let s = &mut self.state;

        // S1: Settings is a full-window route; its own nav replaces both
        // sidebars and the title-bar toggle.
        if s.view == View::Settings {
            egui::CentralPanel::no_frame().show(ui, |ui| {
                ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                views::settings::show(ui, s, &cx);
            });
            return;
        }

        // G1/G2: widths come from the persisted `view:state` (logical px, which
        // are egui points under the zoom factor). Hydration may land after the
        // first frame stored the default, so force the width once.
        let force = refit && !self.resizing;
        let mut left_open = s.left_open;
        let left_panel = Panel::left("left-sidebar")
            .frame(Frame::NONE.fill(t.c.sidebar_bg))
            .resizable(true)
            .show_separator_line(false);
        let left_panel = if force && left_open {
            left_panel.exact_size(plan.left)
        } else {
            left_panel
                .default_size(s.sidebar_width)
                .size_range(view_state::WIDTH_MIN..=plan.left_limit)
        };
        let left =
            left_panel.show_collapsible(ui, &mut left_open, |ui| views::sidebar::show(ui, s, &cx));
        let mut widths = (s.sidebar_width, s.right_sidebar_width);
        if let Some(l) = &left
            && !force
            && left_open
            && (l.response.rect.width() - plan.left).abs() > 0.5
        {
            widths.0 = l.response.rect.width();
        }
        let mut panel_x = 0.0;
        if let Some(l) = left {
            let r = l.response.rect;
            panel_x = r.right();
            ui.painter().vline(
                r.right() - 0.5,
                r.y_range(),
                Stroke::new(1.0, t.c.sidebar_border),
            );
        }
        s.left_open = left_open;

        // Drawn after the centre, so Tab gets to them last.
        let (mut pane_body, mut right_body) = (None, None);
        let mut edges = Vec::new();
        if s.view == View::Workspace
            && s.selected_workspace
                .as_deref()
                .is_some_and(|id| !s.is_archived(id))
        {
            crate::tasks::sync_tab(s);
            let mut right_open = s.right_open;
            let right = Panel::right("right-sidebar")
                .frame(Frame::NONE.fill(t.c.sidebar_bg))
                .resizable(true)
                .show_separator_line(false);
            let right = if force && right_open {
                right.exact_size(plan.right)
            } else {
                right
                    .default_size(s.right_sidebar_width)
                    .size_range(view_state::WIDTH_MIN..=plan.right_limit)
            };
            let right = right.show_collapsible(ui, &mut right_open, crate::ui::deferred::reserve);
            if let Some(r) = right {
                right_body = Some(r.inner);
                let r = r.response.rect;
                if !force && right_open && (r.width() - plan.right).abs() > 0.5 {
                    widths.1 = r.width();
                }
                edges.push((r.left() + 0.5, r.y_range(), t.c.sidebar_border));
            }
            s.right_open = right_open;
            // `DocumentPane`: docked between the chat and the right sidebar.
            let ws = s.selected_workspace.clone().unwrap_or_default();
            if !plan.reader_only && s.documents.pane_for(&ws).is_some() {
                let pane = Panel::right("document-pane")
                    .frame(Frame::NONE.fill(t.c.app_bg))
                    .resizable(true)
                    .show_separator_line(false);
                let pane = if force {
                    pane.exact_size(plan.doc)
                } else {
                    pane.default_size(s.documents.pane_width)
                        .size_range(crate::documents_state::PANE_MIN..=plan.doc_limit)
                };
                let pane = pane.show(ui, crate::ui::deferred::reserve);
                pane_body = Some(pane.inner);
                let r = pane.response.rect;
                if !force && (r.width() - plan.doc).abs() > 0.5 {
                    s.documents.pane_width = r.width();
                }
                edges.push((r.left() + 0.5, r.y_range(), t.c.divider));
            }
        }
        // Persist a resize once the drag ends (`onResizeEnd`).
        let dragging = ui.ctx().input(|i| i.pointer.any_down());
        let changed = (widths.0 - s.sidebar_width).abs() > 0.5
            || (widths.1 - s.right_sidebar_width).abs() > 0.5;
        if changed && dragging {
            self.resizing = true;
        } else if self.resizing && !dragging {
            self.resizing = false;
            if changed {
                s.persist_widths(widths.0.round(), widths.1.round());
            }
        }

        egui::CentralPanel::no_frame().show(ui, |ui| {
            // No fill: `clear_color` already paints `app_bg` under everything.
            ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
            if s.view == View::Workspace {
                views::untrusted::banner(ui, s, cx.t);
            }
            match s.view {
                View::Workspace if plan.reader_only => {
                    views::documents::pane::show_full(ui, s, &cx);
                }
                View::Portfolio => views::factory::portfolio::show(ui, s, &cx),
                View::Documents => views::documents::library::show(ui, s, &cx),
                View::Scheduler => views::scheduler::show(ui, s, &cx),
                View::ScmLists => views::scm_view::show(ui, s, &cx),
                View::Workspace if s.selected_workspace.is_some() => {
                    views::factory::frame::show(ui, s, &cx)
                }
                _ => views::dashboard::show(ui, s, &cx),
            }
        });

        if let Some(body) = pane_body {
            crate::ui::deferred::draw(ui, "document-pane", body, |ui| {
                views::documents::pane::show(ui, s, &cx, crate::documents_state::Target::Pane)
            });
        }
        if let Some(body) = right_body {
            crate::ui::deferred::draw(ui, "right-sidebar", body, |ui| {
                views::right_sidebar::show(ui, s, &cx)
            });
        }
        for (x, y, color) in edges {
            ui.painter().vline(x, y, Stroke::new(1.0, color));
        }

        // G3: the pinned title-bar sidebar toggle:
        // 26×26, `top: (header − 1px − 26) / 2`, pressed while
        // the sidebar shows. Without traffic lights it leads the panel's header.
        let x = chrome.toggle_left(&t) + if self.mac_overlay { 0.0 } else { panel_x };
        let size = t.layout.title_bar_toggle_size;
        let y = (t.layout.workspace_header_h - 1.0 - size) / 2.0;
        Area::new(Id::unique("titlebar-sidebar-toggle"))
            .order(Order::Foreground)
            .fade_in(false)
            .fixed_pos(pos2(x, y))
            .show(ui.ctx(), |ui| {
                let action = "global.toggle-sidebar";
                let tip = views::workspace_meta::title_with_keys(
                    s,
                    crate::i18n::t("common", "panel_toggle_sidebar"),
                    action,
                );
                let resp = crate::ui::chrome::panel_toggle(ui, &t, "sidebar", &tip, s.left_open);
                views::workspace_meta::toggle_badge(ui, s, &t, resp.rect, action);
                if resp.clicked() {
                    s.act(Action::ToggleLeft);
                }
            });
    }

    fn overlays(&mut self, ctx: &egui::Context) {
        let t = self.tokens.clone();
        if let Some(mut p) = self.state.palette.take() {
            let system_dark = ctx.system_theme().is_none_or(|t| t == egui::Theme::Dark);
            let was_files = p.mode == views::palette::Mode::Files;
            let inputs = views::palette::Inputs {
                themes: &self.themes,
                ui_font_size: self.appearance.ui_font_size,
                current_theme: self.appearance.effective_id(system_dark),
                dark_slot: self.appearance.dark_slot(system_dark),
            };
            let (effect, close) =
                views::palette::show_palette(ctx, &t, &mut p, &self.state, &inputs);
            if !close {
                if !was_files
                    && p.mode == views::palette::Mode::Files
                    && let Some(ws) = self.state.selected_workspace.clone()
                {
                    views::palette::refresh_files(&mut self.state, &ws);
                }
                self.state.palette = Some(p);
            }
            if let Some(e) = effect {
                views::palette::run(&mut self.state, e);
            }
        }
        if let Some(mut f) = self.state.finder.take() {
            let (action, close) = views::palette::show_finder(ctx, &t, &mut f, &self.state);
            if !close {
                self.state.finder = Some(f);
            }
            if let Some(a) = action {
                self.state.act(a);
            }
        }
        if self.state.factory.setup.is_some() {
            views::factory::setup_sheet::show(ctx, &t, &mut self.state);
        }
        views::project::tick(&mut self.state);
        if self.state.new_workspace.is_some() {
            let (action, _close) = views::new_workspace::show(ctx, &t, &mut self.state);
            if let Some(a) = action {
                self.state.act(a);
            }
        }
        views::usage::show(ctx, &t, &mut self.state);
        crate::env_state::show(ctx, &t, &mut self.state);
        views::metrics_modal::show(ctx, &t, &mut self.state);
        views::shortcuts_modal::show(ctx, &t, &mut self.state);
        views::repo_dialogs::show(ctx, &t, &mut self.state);
        views::chat::rollback::show(ctx, &t, &mut self.state);
        views::workspace_dialogs::review(ctx, &t, &mut self.state);
        views::guard_dialogs::show(ctx, &t, &mut self.state);
        views::scm_view::create_dialog(ctx, &t, &mut self.state);
        views::remote::show(ctx, &t, &mut self.state);
        views::background_banner::show(ctx, &t);
        views::untrusted::dialog(ctx, &t, &mut self.state);
        views::missing_cli::show(ctx, &t, &mut self.state);
        crate::cleanup::show(ctx, &t, &mut self.state);
        crate::ui::modal::run(ctx, &t, &mut self.state);
        self.state
            .toasts
            .show(ctx, &t, self.state.explorer.edit.is_some());
    }
}

impl ClaudetteApp {
    fn run_automation(&mut self) {
        let theme_id = self.applied.as_ref().map(|(id, _)| id.as_str());
        let theme_id = theme_id.unwrap_or_default();
        self.automation.run_commands(
            &mut self.state,
            &crate::debug_server::FrameInfo { theme_id },
        );
    }
}

impl ClaudetteApp {
    /// An installed update restarts the app once everything has shut down.
    fn restart_into_update(&mut self) {
        if let Some(restart) = self.state.updater.restart.take() {
            crate::backend::updater::install::restart(*restart);
        }
    }
}

impl eframe::App for ClaudetteApp {
    /// Clear straight to the app background, so the central panel needs no
    /// full-window fill of its own (each one is a whole extra layer of GPU
    /// fill per frame).
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        self.tokens.c.app_bg.to_opaque().to_normalized_gamma_f32()
    }

    #[cfg(target_os = "macos")]
    fn leaves_wgpu_frame(&mut self, frame: eframe::WgpuFrame<'_>) -> bool {
        let look = crate::repaint::Look {
            size: frame.size_px,
            pixels_per_point: frame.pixels_per_point,
            clear_color: frame.clear_color,
        };
        self.left_frame =
            self.unchanged
                .check(look, frame.needed, frame.shapes, frame.textures_delta);
        self.left_frame
    }

    #[cfg(not(target_os = "macos"))]
    fn paints_glow(&self) -> bool {
        true
    }

    #[cfg(not(target_os = "macos"))]
    fn paint_glow(&mut self, frame: eframe::GlowFrame<'_>) {
        self.repainter.paint(frame);
        let free = self.repainter.skipped() || self.repainter.unpaced();
        eframe::hold_next_frame(self.pacer.next().filter(|_| free));
    }

    #[cfg(not(target_os = "macos"))]
    fn present_glow(
        &mut self,
        target: eframe::GlowTarget<'_>,
    ) -> Result<(), eframe::glutin::error::Error> {
        self.repainter.present(target)
    }

    /// Runs every pass, including while the window is hidden or minimized:
    /// backend events, tray / menu / IPC requests and notifications keep
    /// flowing in the background.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if !std::mem::replace(&mut self.opened, true) {
            self.wait(ctx, same_frame::OPENING);
        }
        self.drain(ctx);
        crate::scm_state::sync(&mut self.state);
        crate::mcp_follow::sync(&mut self.state);
        crate::scm_state::branches::sync(ctx, &mut self.state);
        self.window_lifecycle(ctx);
        // The dock icon was clicked while the window was hidden (macOS).
        if crate::os::reopen::take() {
            crate::os::OsServices::show(ctx);
            // And go to whoever is waiting (`navigate_to_attention`).
            crate::os::run_tray(&mut self.state, crate::os::tray::TrayClick::Show);
        }
        // A notification was clicked: the window, on its workspace.
        for workspace_id in crate::os::toast::take() {
            crate::os::OsServices::show(ctx);
            let click = crate::os::tray::TrayClick::Workspace(workspace_id);
            crate::os::run_tray(&mut self.state, click);
        }
        // Dock Quit / logout intercepted by `applicationShouldTerminate:` (macOS).
        if crate::os::reopen::take_quit() {
            self.state.act(Action::Os(crate::os::OsAction::Quit));
        }
        self.os.pump(
            ctx,
            &mut self.state,
            &self.backend,
            self.appearance.ui_font_size,
        );
        // Drain queued actions (including `OsAction::Quit` from native menu,
        // tray, or Dock while the window is hidden and `ui()` is skipped).
        self.apply_actions(ctx);
        // Drain PTY output here (not only in `ui()`), so shells in minimized,
        // occluded, or background windows never block on a full reader channel.
        if crate::terminal::actions::pump(&mut self.state) {
            ctx.request_repaint();
        }
        // Boot probation acknowledgement and background update checks run in
        // `logic()` too so a minimized/occluded healthy build is never rolled back.
        crate::backend::updater::frame(ctx, &mut self.state);
        views::remote::tick(ctx, &mut self.state);
        // No `ui()` follows for a covered window, but its driver may ask.
        if ctx.input(|i| i.viewport().visible()) == Some(false) {
            self.run_automation();
            self.automation.end_frame(&mut self.state, ctx);
        }
    }

    /// Runs on normal app exit, Dock Quit, and macOS logout (where winit
    /// calls `save_and_destroy()` before `exit()` so `Drop` may never run).
    #[cfg(target_os = "macos")]
    fn on_exit(&mut self) {
        self.backend.end_shells(self.state.terminals.shell_pids());
        self.backend.shutdown();
        crate::os::data_lock::cleanup_peer_discovery();
        self.restart_into_update();
    }

    #[cfg(not(target_os = "macos"))]
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.backend.end_shells(self.state.terminals.shell_pids());
        self.backend.shutdown();
        crate::os::data_lock::cleanup_peer_discovery();
        self.restart_into_update();
    }

    /// Chords a native menu accelerator swallowed, re-injected so focus
    /// scoping applies (`os::menu`).
    ///
    /// Also where trackpad wheel events are rewritten so they scroll 1:1 in
    /// the frame they arrive (`scroll_input`), and where input-free frames
    /// are paced to the display (`frame_pacing`). The debug driver's
    /// synthetic gestures go in first so they take the same path.
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        // Before the menu's injected Paste (it carries the pasteboard text).
        if raw_input
            .events
            .iter()
            .any(|e| matches!(e, egui::Event::Paste(_)))
            && crate::os::paste_files(ctx, &mut self.state)
        {
            raw_input
                .events
                .retain(|e| !matches!(e, egui::Event::Paste(_)));
        }
        self.clipboard.rewrite_pastes(raw_input);
        self.os.raw_input_hook(raw_input);
        self.automation.raw_input_hook(raw_input);
        if !self.automation.bypass_trackpad_fix() && self.trackpad.normalize(raw_input) {
            ctx.request_repaint();
        }
        // Metal doesn't block on present, so pace repaint loops to the
        // display here. Elsewhere showing a frame does it, or `paint_glow`.
        #[cfg(target_os = "macos")]
        self.pacer.pace(raw_input, self.left_frame);
        #[cfg(not(target_os = "macos"))]
        self.pacer.started(raw_input, self.repainter.unpaced());
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.mac_overlay {
            crate::macos_chrome::inset_traffic_lights(
                frame,
                crate::macos_chrome::TRAFFIC_LIGHT_X,
                crate::macos_chrome::TRAFFIC_LIGHT_Y,
            );
        }
        self.automation.begin_frame();
        // Backend events were drained in `logic` (it runs first, and also
        // while the window is hidden); pick up anything that raced in.
        self.drain(&ctx);
        crate::env_state::sync(&mut self.state, &ctx);
        // Appearance fonts: installed families, loaded off-thread on change.
        let font = |k: &str| self.state.settings.get(k).map_or("", String::as_str);
        theme::system_fonts::sync(&ctx, font("font_family_sans"), font("font_family_mono"));
        #[cfg(target_os = "macos")]
        theme::glyph::set_scale(ctx.native_pixels_per_point().unwrap_or(1.));
        // Japanese / Chinese UI: borrow a system CJK face (loaded once, lazily).
        fonts::ensure_for_language(&ctx, crate::i18n::language());
        self.sync_theme(&ctx);
        self.run_automation();
        let terminal_focused = self.state.terminals.keyboard_focus.take().is_some();
        let editor_focused = std::mem::take(&mut self.state.editor_focused);
        // Injected automation input first, so it reaches the shortcuts like
        // real key presses do.
        self.automation.drive(&ctx);
        let pass = Pass::begin(&ctx, &self.state);
        crate::theme::motion::watch(&ctx);
        crate::ui::shortcut_badge::watch(&ctx);
        self.shortcuts(&ctx, terminal_focused, editor_focused);
        // What a shortcut did shows in this frame, not the next.
        if !self.state.actions.is_empty() {
            self.apply_actions(&ctx);
            self.wait(&ctx, pass.patience());
        }
        crate::ui::focus_ring::before_layout(&ctx);
        self.layout(ui);
        self.overlays(&ctx);
        crate::ui::focus_ring::show(&ctx, &self.tokens);
        self.focus_held = ctx.memory(|m| m.focused().is_some());
        #[cfg(debug_assertions)]
        self.state.documents.probes.show(&ctx, &self.tokens);
        views::devtools::show(&ctx, &mut self.state, &self.tokens, frame.info().cpu_usage);
        let acted = !self.state.actions.is_empty();
        self.apply_actions(&ctx);
        let read = self.wait(&ctx, pass.patience());
        pass.end(&ctx, &self.state, acted, read);
        crate::chat_state::remote_control::on_navigation(&mut self.state);
        crate::workspace_cache::trim_on_dashboard(&ctx, &self.state, self.last_view);
        self.last_view = self.state.view;
        // Theme / zoom changes from this frame's actions take effect now.
        self.sync_theme(&ctx);
        crate::webview::pump(&ctx, frame);
        self.automation.end_frame(&mut self.state, &ctx);
        // Copies to the OS clipboard; links egui asked to open.
        for url in self.clipboard.end_frame(&ctx) {
            if let Some(path) = crate::os::clipboard::normalized_url(&url) {
                self.backend.send(Command::OpenPath { path });
            } else {
                tracing::warn!(target: "claudette::egui", "refusing invalid or unsupported link");
            }
        }
    }
}
