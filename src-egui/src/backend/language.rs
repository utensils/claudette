//! The app's side of `claudette::lsp`: workspace environments in, updates out.
//! Messages go straight to its ordered channel, not through [`super::Command`]:
//! commands run side by side, and an edit must not overtake the one before.

use std::sync::Arc;

use claudette::env_provider::ResolvedEnv;
use claudette::lsp::{self, BoxFuture, Handle, Update};

use super::{Backend, Event, Worker, with_db, workspace_env};
use crate::state::AppState;

struct Host(Worker);

impl lsp::Host for Host {
    fn env(&self, workspace: &str) -> BoxFuture<'static, ResolvedEnv> {
        let (w, id) = (self.0.clone(), workspace.to_owned());
        Box::pin(async move {
            let found = with_db(&w, move |db| {
                let all = db.list_workspaces().map_err(|e| e.to_string())?;
                let ws = all.into_iter().find(|w| w.id == id);
                let ws = ws.ok_or("Workspace not found")?;
                let repo = db.get_repository(&ws.repository_id);
                let repo = repo.map_err(|e| e.to_string())?;
                let repo = repo.ok_or("Repository not found")?;
                let tree = ws.worktree_path.clone().ok_or("No worktree")?;
                Ok(workspace_env::info(&ws, &repo, tree))
            });
            match found.await {
                Ok(info) => workspace_env::resolve(&w, &info, false).await,
                Err(_) => claudette::env::enriched_env(),
            }
        })
    }

    fn emit(&self, update: Update) {
        self.0.emitter.emit(Event::Language(Box::new(update)));
    }
}

pub(super) fn start(w: &Worker) -> Handle {
    Handle::start(w.db_path.clone(), Arc::new(Host(w.clone())))
}

impl Backend {
    /// Tell the language servers what changed in the editor since last frame.
    pub fn sync_language(&self, ctx: &egui::Context, s: &mut AppState) {
        crate::editor::intel::sync(ctx, s, &self.language);
    }
}

/// `Command::FindLanguageServers`: what is installed, for Settings.
pub(super) async fn find(w: &Worker, config: lsp::Config) {
    let found = super::blocking(move || {
        lsp::detect::installed(claudette::env::enriched_path(), |id| {
            config.servers.get(id).cloned().unwrap_or_default()
        })
    });
    if let Ok(found) = found.await {
        w.emitter.emit(Event::LanguageServers(found));
    }
}
