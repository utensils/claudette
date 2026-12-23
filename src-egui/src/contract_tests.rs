//! The wire contracts older CLIs, paired servers and phones rely on, frozen in
//! `contract_fixtures/` from the last release of the Tauri app. Each test that
//! reads a fixture holds this app to it. Never regenerate one from egui's own
//! lists: add a new method by hand, and remove none.

/// A fixture's names.
pub fn names(fixture: &'static str) -> impl Iterator<Item = &'static str> {
    fixture
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
}

pub const IPC_METHODS: &str = include_str!("contract_fixtures/ipc_methods.txt");
pub const FACTORY_IPC_METHODS: &str = include_str!("contract_fixtures/factory_ipc_methods.txt");
pub const REMOTE_HOST_METHODS: &str = include_str!("contract_fixtures/remote_host_methods.txt");
pub const FORWARDED_EVENTS: &str = include_str!("contract_fixtures/forwarded_events.txt");
