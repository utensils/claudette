//! What the first frame needs besides a window, got ready while the system
//! makes one. That takes the longest of anything at launch, and the main
//! thread can only wait for it.

use std::path::PathBuf;
use std::sync::Mutex;
use std::thread::JoinHandle;

use egui::FontDefinitions;

use crate::backend::{Hydration, data};
use crate::theme::{ThemeRegistry, fonts};

/// Fonts and themes, off the main thread.
pub struct Looks(Option<JoinHandle<(FontDefinitions, ThemeRegistry)>>);

impl Looks {
    pub fn start() -> Self {
        let make = || (fonts::definitions(), ThemeRegistry::load());
        Self(spawn("claudette-looks", make))
    }

    pub fn get(self) -> (FontDefinitions, ThemeRegistry) {
        self.0
            .and_then(|t| t.join().ok())
            .unwrap_or_else(|| (fonts::definitions(), ThemeRegistry::load()))
    }
}

type Read = Result<Hydration, String>;

static DATA: Mutex<Option<JoinHandle<Read>>> = Mutex::new(None);

/// Read what `Command::Hydrate` asks for. After the settings migrations.
pub fn read(db_path: PathBuf) {
    let thread = spawn("claudette-hydrate", move || data::read(&db_path));
    if let Ok(mut slot) = DATA.lock() {
        *slot = thread;
    }
}

/// The early read, once. Blocks until it is done.
pub fn take() -> Option<Read> {
    let thread = DATA.lock().ok()?.take()?;
    thread.join().ok()
}

fn spawn<T: Send + 'static>(
    name: &str,
    f: impl FnOnce() -> T + Send + 'static,
) -> Option<JoinHandle<T>> {
    let thread = std::thread::Builder::new().name(name.into()).spawn(f);
    thread.ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_early_read_is_used_once() {
        assert!(take().is_none());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("claudette.db");
        let db = claudette::db::Database::open(&path).unwrap();
        db.set_app_setting("theme_mode", "dark").unwrap();
        read(path);
        let read = take().unwrap().unwrap();
        assert_eq!(read.settings["theme_mode"], "dark");
        assert!(take().is_none(), "a later one reads again");
    }

    #[test]
    fn looks_are_what_the_main_thread_would_make() {
        let (fonts, themes) = Looks::start().get();
        assert_eq!(fonts.families, crate::theme::fonts::definitions().families);
        let id = crate::theme::DEFAULT_DARK;
        assert_eq!(themes.get(id).id, ThemeRegistry::load().get(id).id);
    }
}
