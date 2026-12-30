//! Asks before Claudette quits, or restarts for an update, while something
//! would be lost: a running agent's work, or changes that are only in the
//! window.
//!
//! Every way out that asks goes through here, before the exit is requested.
//! The exit itself is never held up (`RunEvent::ExitRequested`), so a boot that
//! failed its probation, a logout and a shutdown always end the app.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use claudette::db::Database;
use claudette::i18n::{Locale, t};
use tauri::{AppHandle, Manager, Window};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};

use crate::state::AppState;
use crate::tray;

/// Whether the question is on screen. A second one is not asked over it.
#[derive(Clone, Default)]
pub struct Asking(Arc<AtomicBool>);

/// Ends the question, also if its dialog goes away without an answer.
struct Asked(Arc<AtomicBool>);

impl Asking {
    fn begin(&self) -> Option<Asked> {
        let first = !self.0.swap(true, Ordering::SeqCst);
        first.then(|| Asked(self.0.clone()))
    }
}

impl Drop for Asked {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Leaving {
    Quit,
    Update,
}

/// What would be lost now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct AtStake {
    agents: bool,
    unsaved: bool,
}

impl AtStake {
    fn now(state: &AppState) -> Self {
        Self {
            // A map that is in use may well show a running agent.
            agents: state
                .agents
                .try_read()
                .map_or(true, |a| tray::has_running_agents(&a)),
            unsaved: state.window_work.has_unsaved_changes(),
        }
    }

    /// The one question for all of it, or `None` if there is nothing to ask.
    /// An update that was asked for never asked about agents.
    fn message(self, leaving: Leaving) -> Option<&'static str> {
        match (leaving, self.agents, self.unsaved) {
            (Leaving::Quit, true, true) => Some("quit_message_agents_unsaved"),
            (Leaving::Quit, false, true) => Some("quit_message_unsaved"),
            (Leaving::Quit, true, false) => Some("quit_message"),
            (Leaving::Update, true, true) => Some("update_message_agents_unsaved"),
            (Leaving::Update, false, true) => Some("update_message_unsaved"),
            (Leaving::Update, _, false) | (Leaving::Quit, false, false) => None,
        }
    }
}

/// Show the question. `answer` is not called if one is on screen already.
fn ask(
    app: &AppHandle,
    leaving: Leaving,
    message: &str,
    answer: impl FnOnce(bool) + Send + 'static,
) {
    let state = app.state::<AppState>();
    let Some(asked) = state.quit_question.begin() else {
        return;
    };
    let locale = Database::open(&state.db_path)
        .ok()
        .map(|db| tray::locale_from_db(&db))
        .unwrap_or(Locale::En);
    let (title, confirm) = match leaving {
        Leaving::Quit => ("quit_title", "quit_confirm"),
        Leaving::Update => ("update_title", "update_confirm"),
    };
    app.dialog()
        .message(t(locale, message))
        .title(t(locale, title))
        .buttons(MessageDialogButtons::OkCancelCustom(
            t(locale, confirm),
            t(locale, "quit_cancel"),
        ))
        .show(move |confirmed| {
            drop(asked);
            answer(confirmed);
        });
}

/// Quit from a menu: at once, or after the question.
pub fn quit(app: &AppHandle) {
    match AtStake::now(&app.state::<AppState>()).message(Leaving::Quit) {
        Some(message) => ask_to_quit(app, message),
        None => app.exit(0),
    }
}

fn ask_to_quit(app: &AppHandle, message: &str) {
    let handle = app.clone();
    ask(app, Leaving::Quit, message, move |confirmed| {
        if confirmed {
            handle.exit(0);
        }
    });
}

/// What closing the main window does.
#[derive(Debug, PartialEq, Eq)]
enum OnClose {
    /// The page lives on, so nothing is lost.
    Hide,
    Ask(&'static str),
    /// Closing the last window quits.
    Quit,
}

fn on_close(macos: bool, has_tray: bool, stake: AtStake) -> OnClose {
    // On macOS, Cmd+W always hides (standard behavior). Elsewhere the window
    // hides to the tray only while agents run.
    if macos || (has_tray && stake.agents) {
        return OnClose::Hide;
    }
    // Without a tray, running agents alone never held the window open.
    match stake.message(Leaving::Quit) {
        Some(message) if stake.unsaved => OnClose::Ask(message),
        _ => OnClose::Quit,
    }
}

pub fn close_requested(window: &Window, api: &tauri::CloseRequestApi) {
    let app = window.app_handle();
    let state = app.state::<AppState>();
    let has_tray = state.tray_handle.lock().is_ok_and(|g| g.is_some());
    let macos = cfg!(target_os = "macos");
    match on_close(macos, has_tray, AtStake::now(&state)) {
        OnClose::Hide => {
            api.prevent_close();
            let _ = window.hide();
        }
        OnClose::Ask(message) => {
            api.prevent_close();
            ask_to_quit(app, message);
        }
        OnClose::Quit => {}
    }
}

/// Whether an update may go on. Asked again before each step that can't be
/// taken back, as changes are made while it downloads.
pub struct Consent {
    /// The update installs by itself, with nobody there to ask.
    automatic: bool,
    given: bool,
}

impl Consent {
    pub fn new(automatic: bool) -> Self {
        Self {
            automatic,
            given: false,
        }
    }

    pub async fn holds(&mut self, app: &AppHandle) -> bool {
        let stake = AtStake::now(&app.state::<AppState>());
        self.decide(stake, |message| async move {
            let (tell, told) = tokio::sync::oneshot::channel();
            ask(app, Leaving::Update, message, move |confirmed| {
                let _ = tell.send(confirmed);
            });
            told.await.unwrap_or(false)
        })
        .await
    }

    async fn decide<F>(&mut self, stake: AtStake, ask: impl FnOnce(&'static str) -> F) -> bool
    where
        F: Future<Output = bool>,
    {
        let Some(message) = stake.message(Leaving::Update) else {
            return true;
        };
        if !self.automatic && !self.given {
            self.given = ask(message).await;
        }
        self.given
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOTHING: AtStake = AtStake {
        agents: false,
        unsaved: false,
    };
    const AGENTS: AtStake = AtStake {
        agents: true,
        unsaved: false,
    };
    const UNSAVED: AtStake = AtStake {
        agents: false,
        unsaved: true,
    };
    const BOTH: AtStake = AtStake {
        agents: true,
        unsaved: true,
    };

    #[test]
    fn one_question_names_everything_that_would_be_lost() {
        let quit = |stake: AtStake| stake.message(Leaving::Quit);
        assert_eq!(quit(NOTHING), None);
        assert_eq!(quit(AGENTS), Some("quit_message"));
        assert_eq!(quit(UNSAVED), Some("quit_message_unsaved"));
        assert_eq!(quit(BOTH), Some("quit_message_agents_unsaved"));
        let update = |stake: AtStake| stake.message(Leaving::Update);
        assert_eq!(update(NOTHING), None);
        assert_eq!(update(AGENTS), None);
        assert_eq!(update(UNSAVED), Some("update_message_unsaved"));
        assert_eq!(update(BOTH), Some("update_message_agents_unsaved"));
        // All of them exist: a missing one would show as its key.
        for key in [
            "update_title",
            "update_confirm",
            "quit_title",
            "quit_cancel",
        ]
        .into_iter()
        .chain([AGENTS, UNSAVED, BOTH].into_iter().filter_map(quit))
        .chain([UNSAVED, BOTH].into_iter().filter_map(update))
        {
            assert_ne!(t(Locale::En, key), key);
        }
    }

    #[tokio::test]
    async fn what_is_at_stake_is_read_from_the_app() {
        let dir = tempfile::tempdir().unwrap();
        let plugins = claudette::plugin_runtime::PluginRegistry::discover(dir.path());
        let state = AppState::new(dir.path().join("t.db"), dir.path().join("w"), plugins);
        assert_eq!(AtStake::now(&state), NOTHING);
        state.window_work.report(
            crate::window_work::tests::unsaved(),
            std::time::Instant::now(),
        );
        assert_eq!(AtStake::now(&state), UNSAVED);
        let agent = crate::ipc::tests::fresh_agent_state("s", Some(1));
        let mut agents = state.agents.write().await;
        agents.insert("chat".into(), agent);
        // Also while the map can't be read.
        assert_eq!(AtStake::now(&state), BOTH);
        drop(agents);
        assert_eq!(AtStake::now(&state), BOTH);
        state.window_work.page_loads();
        assert_eq!(AtStake::now(&state), AGENTS);
    }

    #[test]
    fn closing_the_window_asks_only_where_it_quits() {
        for stake in [NOTHING, AGENTS, UNSAVED, BOTH] {
            assert_eq!(on_close(true, false, stake), OnClose::Hide);
            assert_eq!(on_close(true, true, stake), OnClose::Hide);
        }
        assert_eq!(on_close(false, true, NOTHING), OnClose::Quit);
        assert_eq!(on_close(false, false, NOTHING), OnClose::Quit);
        assert_eq!(on_close(false, true, AGENTS), OnClose::Hide);
        assert_eq!(on_close(false, false, AGENTS), OnClose::Quit);
        assert_eq!(on_close(false, true, BOTH), OnClose::Hide);
        let unsaved = OnClose::Ask("quit_message_unsaved");
        assert_eq!(on_close(false, true, UNSAVED), unsaved);
        assert_eq!(on_close(false, false, UNSAVED), unsaved);
        let both = OnClose::Ask("quit_message_agents_unsaved");
        assert_eq!(on_close(false, false, BOTH), both);
    }

    #[test]
    fn there_is_one_question_at_a_time() {
        let asking = Asking::default();
        let first = asking.begin().unwrap();
        assert!(asking.begin().is_none());
        // Answered, or its dialog is gone.
        drop(first);
        assert!(asking.begin().is_some());
    }

    #[tokio::test]
    async fn an_update_goes_on_only_with_consent() {
        let never = |_| async { panic!("asked") };
        // Nothing would be lost.
        assert!(Consent::new(false).decide(AGENTS, never).await);
        // Nobody asked for this one, so nobody is asked.
        let mut automatic = Consent::new(true);
        assert!(automatic.decide(NOTHING, never).await);
        assert!(!automatic.decide(UNSAVED, never).await);
        assert!(automatic.decide(NOTHING, never).await);
        // One answer covers the whole update, and a "no" none of it.
        let mut asked = Consent::new(false);
        assert!(!asked.decide(UNSAVED, |_| async { false }).await);
        assert!(asked.decide(UNSAVED, |_| async { true }).await);
        assert!(asked.decide(BOTH, never).await);
    }

    /// The ways out that have to ask do, and the boot's way back never does.
    #[test]
    fn every_way_out_asks_first() {
        let code = |text: &'static str| text.split("#[cfg(test)]\nmod tests").next().unwrap();
        let main = code(include_str!("main.rs"));
        let quit_item = &main[main.find("== \"quit-app\"").unwrap()..];
        assert!(quit_item[..120].contains("quit_guard::quit(app)"));
        let close = &main[main.find("WindowEvent::CloseRequested").unwrap()..];
        assert!(close[..240].contains("quit_guard::close_requested(window, api)"));
        assert!(!main.contains(".exit(0)") && !main.contains("ExitRequested"));
        let tray = code(include_str!("tray.rs"));
        assert!(tray.contains("quit_guard::quit(app)") && !tray.contains(".exit("));
        assert!(!code(include_str!("boot_probation.rs")).contains("quit_guard"));

        let updater = code(include_str!("commands/updater.rs"));
        let mut rest = &updater[updater.find("async fn install_pending_update(").unwrap()..];
        for step in [
            "consent.holds(",
            ".take()",
            "back_up_and_download(",
            "consent.holds(",
            ".install(",
            "consent.holds(",
            "app.restart()",
        ] {
            let at = rest.find(step).unwrap_or_else(|| panic!("{step}"));
            rest = &rest[at + step.len()..];
        }
        assert_eq!(updater.matches(".restart()").count(), 1);
        assert_eq!(updater.matches(".install(").count(), 1);
    }
}
