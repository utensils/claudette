//! What valid versions of `server.toml` showed a running server since its
//! memory last took the file over.
//!
//! A session is checked against the file itself, without the config lock
//! ([`crate::pairing`]), so the server can refuse a device while its memory
//! still holds it. A transaction that reads the file and then can't save
//! leaves memory as it was too. If the file is then lost or broken, memory is all there is
//! to save back. [`Seen`] keeps that repair from giving a device more access
//! than any valid file the server read: one that was missing stays away, and
//! one that had a lower role keeps it.
//!
//! Noting a file waits for nothing: neither the config lock, which another
//! process may be holding, nor the transaction that waits for it.

use std::sync::{Mutex, PoisonError};

use crate::auth::ServerConfig;

/// Each half is one config: the least access that the files it stands for
/// all gave.
#[derive(Default)]
struct Files {
    /// Read before the current transaction looked at the file, or by it.
    before: Option<ServerConfig>,
    /// Read since. Memory may not have these after the transaction either.
    since: Option<ServerConfig>,
}

#[derive(Default)]
pub(crate) struct Seen(Mutex<Files>);

impl Seen {
    fn files(&self) -> std::sync::MutexGuard<'_, Files> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A valid file was read without the lock. Called before anyone acts on
    /// what it says.
    pub(crate) fn note(&self, config: &ServerConfig) {
        add(&mut self.files().since, config);
    }

    /// A transaction is about to read the file.
    pub(crate) fn begin(&self) {
        let mut files = self.files();
        if let Some(since) = files.since.take() {
            add(&mut files.before, &since);
        }
    }

    /// The transaction read a valid file. Memory has it once that succeeds
    /// ([`Self::settle`]).
    pub(crate) fn note_locked(&self, config: &ServerConfig) {
        add(&mut self.files().before, config);
    }

    /// Memory now holds what the file did when the transaction read it.
    pub(crate) fn settle(&self) {
        self.files().before = None;
    }

    /// Take from `config`, about to be saved back over a lost or broken
    /// file, all access that a valid file no longer gave.
    pub(crate) fn limit(&self, config: &mut ServerConfig) {
        let files = self.files();
        for seen in [&files.before, &files.since].into_iter().flatten() {
            config.limit_to(seen);
        }
    }
}

fn add(files: &mut Option<ServerConfig>, config: &ServerConfig) {
    match files {
        Some(least) => least.limit_to(config),
        None => *files = Some(config.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file read while a transaction runs may be newer than what that
    /// transaction read, so it still limits the next repair; one read before
    /// is settled with it.
    #[test]
    fn a_file_read_during_a_transaction_outlives_it() {
        let config = |sessions: &str| -> ServerConfig {
            toml::from_str(&format!(
                "[server]\nname = \"s\"\nport = 1\nbind = \"b\"\n\
                 [auth]\npairing_token = \"t\"\n{sessions}"
            ))
            .unwrap()
        };
        let phone = "[[sessions]]\ntoken = \"p\"\nname = \"p\"\n\
                     created_at = \"\"\nlast_seen = \"\"\n";
        let (with, without) = (config(phone), config("sessions = []\n"));
        let left = |seen: &Seen| {
            let mut memory = with.clone();
            seen.limit(&mut memory);
            memory.sessions.len()
        };
        let seen = Seen::default();
        seen.note(&without);
        seen.note(&with);
        assert_eq!(left(&seen), 0, "a later file gives nothing back");
        seen.begin();
        assert_eq!(left(&seen), 0);
        seen.settle();
        assert_eq!(left(&seen), 1);

        seen.begin();
        seen.note(&without);
        seen.settle();
        assert_eq!(left(&seen), 0, "the transaction may not have read it");
        // One that fails settles nothing.
        seen.begin();
        seen.begin();
        assert_eq!(left(&seen), 0);
    }
}
