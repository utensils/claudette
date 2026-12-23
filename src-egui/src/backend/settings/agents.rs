//! Backend reads/writes for the Agents settings group: agent backend
//! cards, Claude accounts, pinned prompts, Claude CLI flags, documents,
//! scheduled routines and the per-repository page. Every DB op runs on a
//! fresh connection (`with_db`); the operations themselves live in
//! [`ops`] / [`backends`] so tests drive them on a tempdir database.

pub mod accounts;
pub mod auth;
pub mod auto_detect;
pub mod backends;
pub mod discovery;
pub mod mcp;
pub mod net;
#[cfg(test)]
mod net_tests;
pub mod ops;
pub(crate) mod send_probe;
#[cfg(test)]
mod tests;

use claudette::agent_backend::AgentBackendConfig;
use claudette::claude_help::ClaudeFlagDef;
use claudette::model::{ClaudeAccount, PinnedPrompt, Repository, RepositoryClaudeAccounts};

use super::super::{Event, Worker, with_db};
use super::SettingsUpdate;
use backends::{BackendList, SECRET_BUCKET};
use ops::{
    DocsWrite, DocumentsSettingsView, FlagState, PromptFields, RepoConfigInfo, RepoFields,
    RepositoryMcpServer, TaskRow,
};

#[derive(Debug, Clone)]
pub enum Cmd {
    LoadBackends,
    SaveBackend(Box<AgentBackendConfig>),
    /// Store (or, when empty, delete) a backend's API key.
    SaveBackendSecret {
        backend_id: String,
        value: String,
    },
    DeleteBackend(String),
    LoadAccounts,
    WorkspaceAccount {
        workspace: String,
        request: u64,
        choice: Option<claudette::model::WorkspaceClaudeAccountChoice>,
    },
    CreateAccount(String),
    RenameAccount {
        id: String,
        label: String,
    },
    DeleteAccount(String),
    PromptCommands {
        repo_id: Option<String>,
    },
    LoadPinned {
        repo_id: Option<String>,
    },
    /// `token` identifies the editor that asked, so the reply finds it.
    CreatePinned {
        repo_id: Option<String>,
        fields: PromptFields,
        token: u64,
    },
    UpdatePinned {
        id: i64,
        repo_id: Option<String>,
        fields: PromptFields,
        token: u64,
    },
    DeletePinned {
        id: i64,
        repo_id: Option<String>,
    },
    ReorderPinned {
        repo_id: Option<String>,
        ids: Vec<i64>,
    },
    /// The first request discovers available options. Retry refreshes them.
    LoadFlagDefs {
        refresh: bool,
    },
    LoadFlagState {
        repo_id: Option<String>,
    },
    SetFlag {
        repo_id: Option<String>,
        name: String,
        enabled: bool,
        value: Option<String>,
    },
    ClearFlag {
        repo_id: Option<String>,
        name: String,
    },
    LoadDocs,
    WriteDocs(DocsWrite),
    LoadTasks,
    DeleteTask(String),
    LoadRepo(String),
    SaveRepo(Box<RepoFields>),
    SetRepoAccounts {
        repo_id: String,
        assignment: RepositoryClaudeAccounts,
    },
    SetMcpEnabled {
        repo_id: String,
        server_id: String,
        name: String,
        enabled: bool,
    },
    /// Network / CLI actions (`net`).
    Net(net::NetCmd),
}

/// Repository page reads (`getRepoConfig`, remotes, branches, MCPs, accounts).
#[derive(Debug, Clone, Default)]
pub struct RepoData {
    pub config: RepoConfigInfo,
    pub remotes: Vec<String>,
    pub branches: Vec<String>,
    pub mcps: Vec<RepositoryMcpServer>,
    pub accounts: Option<RepositoryClaudeAccounts>,
}

#[derive(Debug, Clone)]
pub enum Update {
    /// Provider switches a detected CLI turned on.
    SwitchedOn(Vec<&'static str>),
    Detected,
    Backends(Result<BackendList, String>),
    /// A card write finished (`id` is the card; `Ok` carries the new list).
    BackendSaved {
        id: String,
        result: Result<Vec<AgentBackendConfig>, String>,
    },
    Accounts(Result<Vec<ClaudeAccount>, String>),
    AccountError(String),
    WorkspaceAccount {
        workspace: String,
        request: u64,
        result: Result<Box<accounts::Selection>, String>,
    },
    PromptCommands {
        repo_id: Option<String>,
        commands: Vec<claudette::slash_commands::SlashCommand>,
    },
    Pinned {
        repo_id: Option<String>,
        result: Result<Vec<PinnedPrompt>, String>,
    },
    PinnedSaved {
        token: u64,
        result: Result<PinnedPrompt, String>,
    },
    PinnedError(String),
    FlagDefs(Result<std::sync::Arc<[ClaudeFlagDef]>, String>),
    FlagState {
        repo_id: Option<String>,
        result: Result<FlagState, String>,
    },
    Docs(Result<DocumentsSettingsView, String>),
    /// A documents write failed (the view reloads either way).
    DocsError(String),
    Tasks(Result<Vec<TaskRow>, String>),
    TaskError(String),
    Repo {
        repo_id: String,
        data: Box<RepoData>,
    },
    RepoSaved(Result<Box<Repository>, String>),
    RepoAccounts {
        repo_id: String,
        result: Result<RepositoryClaudeAccounts, String>,
    },
    RepoError(String),
    Net(Box<net::NetUpdate>),
}

fn emit(w: &Worker, u: Update) {
    w.emitter
        .emit(Event::Settings(Box::new(SettingsUpdate::Agents(u))));
}

fn has_secret(id: &str) -> bool {
    claudette::plugin::load_secure_secret(SECRET_BUCKET, id)
        .ok()
        .flatten()
        .is_some()
}

/// Ask the shell to reload its own copies after a write: the composer's
/// model picker list and the per-repo pinned prompt pills.
async fn refresh_backends(w: &Worker) {
    crate::backend::chat_ops::load_backend_list(w).await;
}

pub async fn dispatch(w: &Worker, cmd: Cmd) {
    match cmd {
        Cmd::LoadBackends => {
            let r = with_db(w, |db| backends::load(db, &has_secret)).await;
            emit(w, Update::Backends(r));
        }
        Cmd::SaveBackend(b) => {
            let id = b.id.clone();
            let result = with_db(w, move |db| backends::save(db, *b, &has_secret)).await;
            emit(w, Update::BackendSaved { id, result });
            refresh_backends(w).await;
        }
        Cmd::SaveBackendSecret { backend_id, value } => {
            let id = backend_id.clone();
            let result = crate::backend::blocking(move || {
                if value.is_empty() {
                    claudette::plugin::delete_secure_secret(SECRET_BUCKET, &backend_id)
                } else {
                    claudette::plugin::save_secure_secret(SECRET_BUCKET, &backend_id, &value)
                }
            })
            .await
            .map_err(|e| e.to_string())
            .and_then(|r| r);
            let result = match result {
                Ok(()) => {
                    with_db(w, |db| backends::load(db, &has_secret).map(|l| l.backends)).await
                }
                Err(e) => Err(e),
            };
            emit(w, Update::BackendSaved { id, result });
            refresh_backends(w).await;
        }
        Cmd::DeleteBackend(id) => {
            let id2 = id.clone();
            let result = with_db(w, move |db| {
                let r = backends::delete(db, &id2, &has_secret);
                if r.is_ok() {
                    let _ = claudette::plugin::delete_secure_secret(SECRET_BUCKET, &id2);
                }
                r
            })
            .await;
            emit(w, Update::BackendSaved { id, result });
            refresh_backends(w).await;
        }
        Cmd::WorkspaceAccount {
            workspace,
            request,
            choice,
        } => {
            let id = workspace.clone();
            let result = with_db(w, move |db| {
                accounts::selection(db, &id, choice.as_ref()).map(Box::new)
            })
            .await;
            emit(
                w,
                Update::WorkspaceAccount {
                    workspace,
                    request,
                    result,
                },
            );
        }
        Cmd::LoadAccounts => {
            let r = with_db(w, ops::list_accounts).await;
            emit(w, Update::Accounts(r));
        }
        Cmd::CreateAccount(label) => {
            let r = with_db(w, move |db| {
                claudette::claude_accounts::create_account(db, &label).map(|_| ())
            })
            .await;
            account_done(
                w,
                r.map_err(|e| account_error("claude_accounts_create_failed", &e)),
            )
            .await;
        }
        Cmd::RenameAccount { id, label } => {
            let r = with_db(w, move |db| ops::rename_account(db, &id, &label)).await;
            account_done(w, r).await;
        }
        Cmd::DeleteAccount(id) => {
            let r = claudette::claude_accounts::delete_account(&w.db_path, &id).await;
            account_done(
                w,
                r.map_err(|e| account_error("claude_accounts_remove_failed", &e)),
            )
            .await;
        }
        Cmd::PromptCommands { repo_id } => {
            let id = repo_id.clone();
            let commands = with_db(w, move |db| {
                let path = id
                    .as_deref()
                    .map(|id| db.get_repository(id))
                    .transpose()
                    .map_err(|e| e.to_string())?
                    .flatten()
                    .map(|r| std::path::PathBuf::from(r.path));
                Ok(claudette::slash_commands::discover_slash_commands(
                    path.as_deref(),
                ))
            })
            .await
            .unwrap_or_default();
            emit(w, Update::PromptCommands { repo_id, commands });
        }
        Cmd::LoadPinned { repo_id } => load_pinned(w, repo_id).await,
        Cmd::CreatePinned {
            repo_id,
            fields,
            token,
        } => {
            let rid = repo_id.clone();
            let result =
                with_db(w, move |db| ops::create_pinned(db, rid.as_deref(), &fields)).await;
            emit(w, Update::PinnedSaved { token, result });
            load_pinned(w, repo_id).await;
        }
        Cmd::UpdatePinned {
            id,
            repo_id,
            fields,
            token,
        } => {
            let result = with_db(w, move |db| ops::update_pinned(db, id, &fields)).await;
            emit(w, Update::PinnedSaved { token, result });
            load_pinned(w, repo_id).await;
        }
        Cmd::DeletePinned { id, repo_id } => {
            if let Err(e) = with_db(w, move |db| ops::delete_pinned(db, id)).await {
                emit(w, Update::PinnedError(e));
            }
            load_pinned(w, repo_id).await;
        }
        Cmd::ReorderPinned { repo_id, ids } => {
            let rid = repo_id.clone();
            if let Err(e) =
                with_db(w, move |db| ops::reorder_pinned(db, rid.as_deref(), &ids)).await
            {
                emit(w, Update::PinnedError(e));
            }
            load_pinned(w, repo_id).await;
        }
        Cmd::LoadFlagDefs { refresh } => {
            let result = w.runtime.flag_defs.load(refresh).await;
            emit(w, Update::FlagDefs(result));
        }
        Cmd::LoadFlagState { repo_id } => load_flags(w, repo_id).await,
        Cmd::SetFlag {
            repo_id,
            name,
            enabled,
            value,
        } => {
            let rid = repo_id.clone();
            let r = with_db(w, move |db| {
                ops::set_flag(db, rid.as_deref(), &name, enabled, value.as_deref())
            })
            .await;
            flags_done(w, repo_id, r).await;
        }
        Cmd::ClearFlag { repo_id, name } => {
            let rid = repo_id.clone();
            let r = with_db(w, move |db| ops::clear_flag(db, rid.as_deref(), &name)).await;
            flags_done(w, repo_id, r).await;
        }
        Cmd::LoadDocs => load_docs(w).await,
        Cmd::WriteDocs(write) => {
            if let Err(e) = with_db(w, move |db| ops::docs_write(db, &write)).await {
                emit(w, Update::DocsError(e));
            }
            load_docs(w).await;
        }
        Cmd::LoadTasks => {
            let r = with_db(w, ops::list_tasks).await;
            emit(w, Update::Tasks(r));
        }
        Cmd::DeleteTask(id) => {
            if let Err(e) = with_db(w, move |db| ops::delete_task(db, &id)).await {
                emit(w, Update::TaskError(e));
            }
            let r = with_db(w, ops::list_tasks).await;
            emit(w, Update::Tasks(r));
        }
        Cmd::LoadRepo(repo_id) => load_repo(w, repo_id).await,
        Cmd::SaveRepo(fields) => {
            let r = with_db(w, move |db| ops::save_repo(db, &fields).map(Box::new)).await;
            emit(w, Update::RepoSaved(r));
        }
        Cmd::SetRepoAccounts {
            repo_id,
            assignment,
        } => {
            let rid = repo_id.clone();
            let result = with_db(w, move |db| ops::set_repo_accounts(db, &rid, &assignment)).await;
            emit(w, Update::RepoAccounts { repo_id, result });
        }
        Cmd::SetMcpEnabled {
            repo_id,
            server_id,
            name,
            enabled,
        } => {
            net::toggle(w, repo_id, server_id, name, enabled).await;
        }
        Cmd::Net(c) => net::dispatch(w, c).await,
    }
}

/// The localized toast for a failed account change; the cause is logged.
fn account_error(key: &'static str, cause: &str) -> String {
    tracing::warn!(target: "claudette::egui", error = %cause, key, "Claude account change failed");
    crate::i18n::t("settings", key).into()
}

async fn account_done(w: &Worker, r: Result<(), String>) {
    if let Err(e) = r {
        emit(w, Update::AccountError(e));
    }
    let r = with_db(w, ops::list_accounts).await;
    emit(w, Update::Accounts(r));
}

async fn load_pinned(w: &Worker, repo_id: Option<String>) {
    let rid = repo_id.clone();
    let result = with_db(w, move |db| ops::list_pinned(db, rid.as_deref())).await;
    emit(w, Update::Pinned { repo_id, result });
}

async fn load_flags(w: &Worker, repo_id: Option<String>) {
    let rid = repo_id.clone();
    let result = with_db(w, move |db| ops::flag_state(db, rid.as_deref())).await;
    emit(w, Update::FlagState { repo_id, result });
}

async fn flags_done(w: &Worker, repo_id: Option<String>, r: Result<(), String>) {
    if let Err(e) = r {
        emit(
            w,
            Update::FlagState {
                repo_id: repo_id.clone(),
                result: Err(e),
            },
        );
    }
    load_flags(w, repo_id).await;
}

async fn load_docs(w: &Worker) {
    let r = with_db(w, |db| Ok(ops::docs_view(db))).await;
    emit(w, Update::Docs(r));
}

async fn load_repo(w: &Worker, repo_id: String) {
    let rid = repo_id.clone();
    let read = with_db(w, move |db| {
        let repo = db
            .get_repository(&rid)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "Repository not found".to_string())?;
        let (mcps, imported) = mcp::initial_rows(db, &rid)?;
        let accounts = ops::repo_accounts(db, &rid).ok();
        Ok((repo.path, repo.base_branch, mcps, accounts, imported))
    })
    .await;
    let (path, base, mcps, accounts, imported) = match read {
        Ok(data) => data,
        Err(error) => {
            emit(w, Update::RepoError(error));
            return;
        }
    };
    if imported && let Err(error) = mcp::invalidate(w, Some(&repo_id), None).await {
        emit(w, Update::RepoError(error));
    }
    let p = path.clone();
    let config = crate::backend::blocking(move || ops::repo_config(std::path::Path::new(&p)))
        .await
        .unwrap_or_default();
    let remotes = claudette::git::list_remotes(&path)
        .await
        .unwrap_or_default();
    let mut branches = claudette::git::list_remote_tracking_branches(&path)
        .await
        .unwrap_or_default();
    if branches.is_empty() {
        branches = claudette::git::list_branches(&path)
            .await
            .unwrap_or_default();
    } else if let Some(base) = base
        && !branches.contains(&base)
        && claudette::git::local_branch_exists(&path, &base)
            .await
            .unwrap_or(false)
    {
        // A project created locally can acquire a remote later. Its
        // selected local base still exists even if the remote differs.
        branches.insert(0, base);
    }
    emit(
        w,
        Update::Repo {
            repo_id,
            data: Box::new(RepoData {
                config,
                remotes,
                branches,
                mcps,
                accounts,
            }),
        },
    );
}
